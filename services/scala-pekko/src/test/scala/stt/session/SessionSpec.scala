package stt.session

import scala.concurrent.duration.{DurationInt, FiniteDuration}
import scala.concurrent.{ExecutionContext, Future, Promise}
import scala.util.Try

import io.circe.parser.parse
import munit.FunSuite
import org.apache.pekko.actor.testkit.typed.scaladsl.{ActorTestKit, TestProbe}
import org.apache.pekko.actor.typed.scaladsl.adapter.*
import org.apache.pekko.http.scaladsl.model.ws.{BinaryMessage, Message, TextMessage}
import org.apache.pekko.stream.Materializer
import org.apache.pekko.stream.scaladsl.{Sink, Source}
import org.apache.pekko.util.ByteString
import stt.Config
import stt.inference.{InferenceClient, InferenceFailure}
import stt.protocol.*

final class SessionSpec extends FunSuite:

  private val testKit = ActorTestKit("session-spec")
  private given Materializer = Materializer(testKit.system)

  override def afterAll(): Unit = testKit.shutdownTestKit()

  private val config: Config = Config(
    port = 2500,
    inferenceUrl = "http://stub",
    inferenceTimeout = 1.second,
    cpuPasses = 4,
    modelDelayMs = 75L,
    flushInterval = 1.second,
    flushPhaseJitter = 0.millis,
    partialChannelDepth = 4
  )

  private val start = TextMessage.Strict("""{"type":"start"}""")

  private def frame(fill: Byte): Array[Byte] = Array.fill[Byte](Protocol.FrameBytes)(fill)

  private def batch(firstSeq: Long, fills: Byte*): Batch =
    val data = fills.flatMap(frame).toArray
    Batch(data, data.length, firstSeq, firstSeq + fills.length - 1, 0L, 0L)

  final private class RecordingOutbox(refuse: Int = 0) extends SessionOutbox:
    private val refused = java.util.concurrent.atomic.AtomicInteger(0)
    val sent = java.util.concurrent.ConcurrentLinkedQueue[String]()
    val closes = java.util.concurrent.ConcurrentLinkedQueue[Int]()

    override def sendText(payload: String): Boolean =
      if refused.getAndIncrement() < refuse then false
      else
        sent.add(payload): Unit
        true

    override def close(code: Int, reason: String): Unit = closes.add(code): Unit
    override def complete(): Unit = ()

  final private class RecordingInference(reply: Int => Future[InferResponse]) extends InferenceClient:
    val bodies = java.util.concurrent.ConcurrentLinkedQueue[Array[Byte]]()

    override def infer(body: Array[Byte], length: Int, cpuPasses: Int)(using ExecutionContext): Future[InferResponse] =
      bodies.add(body.take(length)): Unit
      reply(bodies.size)

  private def ok(length: Int): Future[InferResponse] =
    Future.successful(InferResponse(1.5, 2L, 3L, (length / 2).toLong, "now", length.toLong))

  private def seqs(outbox: RecordingOutbox): List[(Long, Long)] =
    outbox.sent.toArray.toList.map { t =>
      val c = parse(t.toString).toOption.get.hcursor
      (c.downField("oldest_frame_seq").as[Long].toOption.get, c.downField("newest_frame_seq").as[Long].toOption.get)
    }

  test("flush builds a partial from the batch") {
    val outbox = RecordingOutbox()
    val ref = testKit.spawn(SessionActor(config, RecordingInference(_ => ok(640)), outbox))
    ref ! SessionActor.Flush(Some(batch(1L, 0x01)), System.nanoTime())
    eventually(1.second, 10.millis)(assertEquals(outbox.sent.size, 1))
    val node = parse(outbox.sent.peek()).toOption.get.hcursor
    assertEquals(node.downField("type").as[String], Right("partial"))
    assertEquals(node.downField("oldest_frame_seq").as[Long], Right(1L))
    assertEquals(node.downField("newest_frame_seq").as[Long], Right(1L))
    assertEquals(node.downField("frames").as[Int], Right(1))
  }

  test("a burst of ticks behind a stalled request is merged once, contiguous, with the dispatching tick's lateness") {
    val gate = Promise[InferResponse]()
    val inference = RecordingInference(n => if n == 1 then gate.future else ok(3 * 640))
    val outbox = RecordingOutbox()
    val ref = testKit.spawn(SessionActor(config, inference, outbox))

    ref ! SessionActor.Flush(Some(batch(1L, 0x01)), System.nanoTime())
    eventually(1.second, 10.millis)(assertEquals(inference.bodies.size, 1))
    ref ! SessionActor.Flush(Some(batch(2L, 0x02)), System.nanoTime())
    ref ! SessionActor.Flush(None, System.nanoTime())
    ref ! SessionActor.Flush(Some(batch(3L, 0x03, 0x04)), System.nanoTime())
    ref ! SessionActor.Flush(Some(batch(5L, 0x05)), System.nanoTime())
    Thread.sleep(100)
    assertEquals(inference.bodies.size, 1)

    gate.success(InferResponse(0.0, 0L, 0L, 320L, "x", 640L)): Unit
    eventually(1.second, 10.millis)(assertEquals(outbox.sent.size, 1))
    // The tick that dispatches was due 400 ms ago, as after a stalled dispatcher.
    ref ! SessionActor.Flush(None, System.nanoTime() - 400_000_000L)
    eventually(1.second, 10.millis)(assertEquals(outbox.sent.size, 2))
    assertEquals(seqs(outbox), List((1L, 1L), (2L, 5L)))
    assertEquals(inference.bodies.toArray.toList.last.asInstanceOf[Array[Byte]].toSeq, batch(2L, 2, 3, 4, 5).data.toSeq)
    val lateness =
      parse(outbox.sent.toArray.last.toString).toOption.get.hcursor.downField("flush_lateness_ms").as[Double]
    assert(lateness.exists(ms => ms >= 400.0 && ms < 2000.0), lateness)
  }

  test("an error envelope counts frames held by the actor and by the stage as gateway_buffer_frames") {
    val gate = Promise[InferResponse]()
    val inference = RecordingInference(_ => gate.future)
    val outbox = RecordingOutbox()
    val ref = testKit.spawn(SessionActor(config, inference, outbox, () => 7))
    ref ! SessionActor.Flush(Some(batch(1L, 0x01)), System.nanoTime())
    eventually(1.second, 10.millis)(assertEquals(inference.bodies.size, 1))
    ref ! SessionActor.Flush(Some(batch(2L, 0x02, 0x03)), System.nanoTime())
    Thread.sleep(50)
    gate.failure(InferenceFailure(ErrorStage.InferenceRequest, ErrorKind.Timeout, "timed out", None, true)): Unit
    eventually(1.second, 10.millis)(assertEquals(outbox.sent.size, 1))
    val node = parse(outbox.sent.peek()).toOption.get.hcursor
    assertEquals(node.downField("gateway_buffer_frames").as[Int], Right(9))
  }

  test("a client that vanishes mid-session stops the session actor and the stage's flush timer") {
    val deadLetters = testKit.createTestProbe[org.apache.pekko.actor.DeadLetter]()
    testKit.system.eventStream ! org.apache.pekko.actor.typed.eventstream.EventStream.Subscribe(deadLetters.ref)
    val vanish = Source.future(
      org.apache.pekko.pattern.after(300.millis)(Future.failed(RuntimeException("connection reset")))(using
        testKit.system
      )
    )
    val session = Source(List[Message](start, binary(frame(1))))
      .concat(vanish)
      .viaMat(stt.server.SttSessionFlow.create(config, RecordingInference(_ => ok(640)), CloseIntent())(using
      testKit.system))(
        org.apache.pekko.stream.scaladsl.Keep.right
      )
      .to(Sink.ignore)
      .run()
    testKit.createTestProbe[Nothing]().expectTerminated(session, 3.seconds)
    // A surviving timer would keep sending `Flush` to the stopped actor every second.
    val deadline = 2.seconds.fromNow
    while deadline.hasTimeLeft() do
      Try(deadLetters.receiveMessage(deadline.timeLeft.max(1.milli))).foreach { d =>
        assert(!(d.recipient == session.toClassic && d.message.isInstanceOf[SessionActor.Flush]), d)
      }
  }

  test("inference failure produces an error envelope on the wire") {
    val failing = RecordingInference(_ =>
      Future.failed(InferenceFailure(ErrorStage.InferenceRequest, ErrorKind.Timeout, "timed out", None, true))
    )
    val outbox = RecordingOutbox()
    val ref = testKit.spawn(SessionActor(config, failing, outbox))
    ref ! SessionActor.Flush(Some(batch(1L, 0x01)), System.nanoTime())
    eventually(1.second, 10.millis)(assertEquals(outbox.sent.size, 1))
    val node = parse(outbox.sent.peek()).toOption.get.hcursor
    assertEquals(node.downField("type").as[String], Right("error"))
    assertEquals(node.downField("kind").as[String], Right("timeout"))
    assertEquals(node.downField("retryable").as[Boolean], Right(true))
  }

  test("full outbound buffer holds the inflight slot instead of dropping the partial") {
    val inference = RecordingInference(_ => ok(640))
    val outbox = RecordingOutbox(refuse = 2)
    val ref = testKit.spawn(SessionActor(config, inference, outbox))

    ref ! SessionActor.Flush(Some(batch(1L, 0x01)), System.nanoTime())
    eventually(1.second, 10.millis)(assertEquals(inference.bodies.size, 1))
    ref ! SessionActor.Flush(Some(batch(2L, 0x02)), System.nanoTime())
    Thread.sleep(100)
    assertEquals(inference.bodies.size, 1)
    assertEquals(outbox.sent.size, 0)
    ref ! SessionActor.Flush(None, System.nanoTime())
    eventually(1.second, 10.millis)(assertEquals(outbox.sent.size, 2))
    assertEquals(seqs(outbox), List((1L, 1L), (2L, 2L)))
  }

  private def binary(bytes: Array[Byte]): BinaryMessage.Strict = BinaryMessage.Strict(ByteString(bytes))

  /** Runs messages through `FrameBatcher` with a probe in place of the session actor. */
  private def batcher(messages: Message*)(flushInterval: FiniteDuration): TestProbe[SessionActor.Command] =
    val probe = testKit.createTestProbe[SessionActor.Command]()
    Source(messages.toList)
      .concat(Source.maybe[Message])
      .runWith(
        Sink.fromGraph(FrameBatcher(config.copy(flushInterval = flushInterval))).mapMaterializedValue(
          _.attach(probe.ref)
        )
      )
    probe

  private def flushedBatch(probe: TestProbe[SessionActor.Command]): Batch =
    probe.expectMessageType[SessionActor.Flush](3.seconds).batch.get

  test("batcher hands every frame to the actor once per tick, in order") {
    val probe = batcher(start, binary(frame(1)), binary(frame(2)))(flushInterval = 200.millis)
    val b = flushedBatch(probe)
    assertEquals((b.oldestSeq, b.newestSeq, b.frames), (1L, 2L, 2))
    assertEquals(b.data.take(b.length).toSeq, (frame(1) ++ frame(2)).toSeq)
    assertEquals(probe.expectMessageType[SessionActor.Flush].batch, None)
  }

  test("a late flush with more than one batch worth of frames keeps every frame") {
    val frames = (1 to 130).map(i => frame(i.toByte))
    val probe = batcher(start +: frames.map(binary)*)(flushInterval = 500.millis)
    val b = flushedBatch(probe)
    assertEquals((b.oldestSeq, b.newestSeq, b.frames), (1L, 130L, 130))
    assertEquals(b.data.take(b.length).toSeq, frames.flatten)
  }

  test("invalid input requests the contract close code") {
    val cases = List[(List[Message], Int)](
      List(TextMessage.Strict("not-json")) -> Protocol.CloseProtocolError,
      List(TextMessage.Strict("""{"type":"stop"}""")) -> Protocol.CloseProtocolError,
      List(binary(frame(1))) -> Protocol.CloseProtocolError,
      List(start, start) -> Protocol.CloseProtocolError,
      List(start, binary(new Array[Byte](641))) -> Protocol.CloseUnsupportedData,
      List(start, BinaryMessage.Strict(ByteString.empty)) -> Protocol.CloseUnsupportedData,
      List(start, BinaryMessage.Streamed(Source.single(ByteString(new Array[Byte](640))))) -> Protocol.CloseUnsupportedData
    )
    cases.foreach { (messages, code) =>
      val probe = batcher(messages*)(flushInterval = 50.millis)
      assertEquals(probe.expectMessageType[SessionActor.CloseRequested].code, code, messages)
      probe.expectNoMessage(150.millis)
    }
  }

  test("close request reaches the outbox with its code") {
    val outbox = RecordingOutbox()
    val ref = testKit.spawn(SessionActor(config, RecordingInference(_ => ok(640)), outbox))
    ref ! SessionActor.CloseRequested(Protocol.CloseUnsupportedData, Protocol.ReasonBadFrameSize)
    eventually(1.second, 10.millis)(assertEquals(outbox.closes.peek(), Protocol.CloseUnsupportedData))
  }

  private def eventually(total: FiniteDuration, interval: FiniteDuration)(assertion: => Unit): Unit =
    val deadline = System.nanoTime() + total.toNanos
    var lastError: Option[Throwable] = None
    var done = false
    while !done && System.nanoTime() < deadline do
      Try(assertion).fold(
        t => {
          lastError = Some(t)
          Thread.sleep(interval.toMillis)
        },
        _ => done = true
      )
    if !done then lastError.foreach(throw _)

package stt.server

import scala.concurrent.duration.DurationInt
import scala.concurrent.{Await, ExecutionContext, Future}

import munit.FunSuite
import org.apache.pekko.actor.testkit.typed.scaladsl.ActorTestKit
import org.apache.pekko.actor.typed.ActorSystem
import org.apache.pekko.event.Logging
import org.apache.pekko.http.impl.engine.ws.SttWebSocket
import org.apache.pekko.http.scaladsl.Http
import org.apache.pekko.http.scaladsl.model.HttpResponse
import org.apache.pekko.http.scaladsl.model.ws.{
  BinaryMessage,
  Message,
  PeerClosedConnectionException,
  TextMessage,
  WebSocketRequest,
  WebSocketUpgrade
}
import org.apache.pekko.http.scaladsl.settings.ServerSettings
import org.apache.pekko.stream.scaladsl.{Flow, Sink, Source}
import org.apache.pekko.stream.{FlowShape, Graph}
import org.apache.pekko.util.ByteString
import stt.Config
import stt.inference.InferenceClient
import stt.protocol.InferResponse
import stt.session.CloseIntent

final class ServerSpec extends FunSuite:

  private val testKit = ActorTestKit("server-spec")
  private given system: ActorSystem[Nothing] = testKit.system

  override def afterAll(): Unit = testKit.shutdownTestKit()

  private val config = Config.load(_ => None)

  private val bodies = java.util.concurrent.ConcurrentLinkedQueue[Array[Byte]]()

  private val inference: InferenceClient = new InferenceClient:
    override def infer(body: Array[Byte], length: Int, cpuPasses: Int)(using ExecutionContext): Future[InferResponse] =
      bodies.add(body.take(length)): Unit
      Future.successful(InferResponse(0.0, 0L, 0L, 320L, "x", length.toLong))

  private lazy val port: Int =
    val settings = ServerSettings(system.classicSystem)
    Await
      .result(
        Http().newServerAt("127.0.0.1", 0).withSettings(settings).bind(Server.routes(config, inference, settings)),
        5.seconds
      )
      .localAddress
      .getPort

  private def closeCodeAfter(messages: Message*): Option[Int] =
    val closed = Http()
      .singleWebSocketRequest(
        WebSocketRequest(s"ws://127.0.0.1:$port/ws/stt"),
        Flow.fromSinkAndSourceMat(Sink.ignore, Source(messages.toList).concat(Source.maybe[Message]))((done, _) => done)
      )
      ._2
    Await.ready(closed, 5.seconds).value.get.failed.toOption.collect { case e: PeerClosedConnectionException =>
      e.closeCode
    }

  test("invalid first message closes 1002") {
    assertEquals(closeCodeAfter(TextMessage.Strict("not-json")), Some(1002))
    assertEquals(closeCodeAfter(TextMessage.Strict("""{"type":"stop"}""")), Some(1002))
    assertEquals(closeCodeAfter(BinaryMessage.Strict(ByteString(new Array[Byte](640)))), Some(1002))
  }

  test("invalid binary frame size closes 1003") {
    val start = TextMessage.Strict("""{"type":"start"}""")
    for size <- List(0, 10, 639, 641) do
      assertEquals(closeCodeAfter(start, BinaryMessage.Strict(ByteString(new Array[Byte](size)))), Some(1003), size)
  }

  test("an upgrade that isn't Pekko's low-level one fails loudly instead of falling back to close code 1000") {
    var fellBack = false
    val foreign = new WebSocketUpgrade:
      override def requestedProtocols: Seq[String] = Nil
      override def handleMessages(
          handler: Graph[FlowShape[Message, Message], Any],
          subprotocol: Option[String]
      ): HttpResponse =
        fellBack = true
        HttpResponse()
    val err = intercept[IllegalStateException](
      SttWebSocket.handleMessages(
        foreign,
        Flow[Message],
        CloseIntent(),
        ServerSettings(system.classicSystem).websocketSettings,
        Logging(system.classicSystem, "server-spec")
      )
    )
    assert(err.getMessage.contains("UpgradeToWebSocketLowLevel"), err.getMessage)
    assert(!fellBack, "must not delegate to the message-level handleMessages")
  }

  /** Minimal blocking WebSocket client speaking raw frames, for control frames and fragmentation. */
  final private class RawWs extends AutoCloseable:
    private val socket = java.net.Socket("127.0.0.1", port)
    socket.setSoTimeout(8000)
    private val out = socket.getOutputStream
    private val in = java.io.DataInputStream(socket.getInputStream)
    out.write(
      ("GET /ws/stt HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").getBytes
    )
    private val head = StringBuilder()
    while !head.endsWith("\r\n\r\n") do head += in.readByte().toChar
    assert(head.startsWith("HTTP/1.1 101"), head.toString)

    // Zero mask key, so the masked payload equals the plain one.
    def send(opcode: Int, payload: Array[Byte], fin: Boolean = true): Unit =
      val len = payload.length
      val lenBytes = if len < 126 then Array((0x80 | len).toByte) else Array(0xfe.toByte, (len >> 8).toByte, len.toByte)
      out.write(Array(((if fin then 0x80 else 0) | opcode).toByte) ++ lenBytes ++ new Array[Byte](4) ++ payload)

    def read(): (Int, Array[Byte]) =
      val opcode = in.readUnsignedByte() & 0x0f
      val len = in.readUnsignedByte() match
        case 126 => in.readUnsignedShort()
        case n => n
      (opcode, in.readNBytes(len))

    def write(bytes: Array[Byte]): Unit = out.write(bytes)

    def readCloseCode(): Int =
      val (opcode, payload) = read()
      assertEquals(opcode, 0x8)
      ((payload(0) & 0xff) << 8) | (payload(1) & 0xff)

    def eof(): Boolean = in.read() == -1
    override def close(): Unit = socket.close()

  private def startBytes = """{"type":"start"}""".getBytes

  test("server answers a ping with a pong carrying the same payload") {
    val ws = RawWs()
    try
      ws.send(0x9, "hi".getBytes)
      val (opcode, payload) = ws.read()
      assertEquals((opcode, String(payload)), (0xa, "hi"))
    finally ws.close()
  }

  test("a binary message fragmented across WebSocket frames is reassembled into one 640-byte frame") {
    val ws = RawWs()
    try
      val split = Array.tabulate[Byte](640)(i => (i % 7).toByte)
      val whole = Array.fill[Byte](640)(9)
      bodies.clear()
      ws.send(0x1, startBytes)
      ws.send(0x2, split.take(100), fin = false)
      ws.send(0x0, split.drop(100))
      ws.send(0x2, whole)
      val (opcode, payload) = ws.read()
      assertEquals(opcode, 0x1)
      val partial = io.circe.parser.parse(String(payload)).toOption.get.hcursor
      assertEquals(partial.downField("type").as[String], Right("partial"))
      assertEquals(partial.downField("oldest_frame_seq").as[Long], Right(1L))
      assertEquals(partial.downField("newest_frame_seq").as[Long], Right(2L))
      assertEquals(partial.downField("audio_bytes").as[Long], Right(1280L))
      assertEquals(bodies.peek().toSeq, (split ++ whole).toSeq)
    finally ws.close()
  }

  test("a normal client close is answered promptly with a close frame and the TCP close") {
    val ws = RawWs()
    try
      ws.send(0x1, startBytes)
      ws.send(0x2, new Array[Byte](640))
      val startedAt = System.nanoTime()
      ws.send(0x8, Array(0x03.toByte, 0xe8.toByte))
      assertEquals(ws.read()._1, 0x8)
      assert(ws.eof(), "server must close the TCP connection after the close handshake")
      assert(System.nanoTime() - startedAt < 500_000_000L, "close took longer than 500 ms")
    finally ws.close()
  }

  test("a fragmented start is accepted and a fragmented 641-byte binary message closes 1003") {
    val ws = RawWs()
    try
      ws.send(0x1, startBytes.take(5), fin = false)
      ws.send(0x0, startBytes.drop(5))
      ws.send(0x2, new Array[Byte](600), fin = false)
      ws.send(0x0, new Array[Byte](41))
      assertEquals(ws.readCloseCode(), 1003)
    finally ws.close()
  }

  test("a binary frame whose header claims 2^40 bytes closes 1003 after its first chunk, without buffering it") {
    val ws = RawWs()
    try
      ws.send(0x1, startBytes)
      val length = Array.tabulate[Byte](8)(i => (1L << 40 >>> (8 * (7 - i))).toByte)
      ws.write(Array(0x82.toByte, (0x80 | 127).toByte) ++ length ++ new Array[Byte](4) ++ new Array[Byte](1000))
      val startedAt = System.nanoTime()
      assertEquals(ws.readCloseCode(), 1003)
      assert(System.nanoTime() - startedAt < 1_000_000_000L)
    finally ws.close()
  }

  test("an oversized fragmented text message closes 1002 at once") {
    val ws = RawWs()
    try
      ws.send(0x1, Array.fill[Byte](5000)(' '.toByte), fin = false)
      assertEquals(ws.readCloseCode(), 1002)
    finally ws.close()
  }

  test("a fragmented binary message that never finishes is closed 1003 after the 5 s assembly bound") {
    val ws = RawWs()
    try
      ws.send(0x1, startBytes)
      ws.send(0x2, new Array[Byte](100), fin = false)
      val startedAt = System.nanoTime()
      assertEquals(ws.readCloseCode(), 1003)
      val elapsedMs = (System.nanoTime() - startedAt) / 1_000_000L
      assert(elapsedMs >= 4500L && elapsedMs < 7000L, elapsedMs)
    finally ws.close()
  }

  test("frame-level protocol errors (reserved bit, unmasked client frame) close 1002") {
    for frame <- List(
        Array(0xc2.toByte, 0x82.toByte, 0, 0, 0, 0, 1, 2), // RSV1 set
        Array(0x82.toByte, 0x02.toByte, 1, 2) // no mask bit
      )
    do
      val ws = RawWs()
      try
        ws.send(0x1, startBytes)
        ws.write(frame.map(_.toByte))
        assertEquals(ws.readCloseCode(), 1002, frame.toSeq)
      finally ws.close()
  }

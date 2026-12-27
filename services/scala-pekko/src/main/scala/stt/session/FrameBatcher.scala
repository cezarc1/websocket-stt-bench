package stt.session

import java.util.Arrays
import java.util.concurrent.atomic.AtomicInteger

import scala.concurrent.duration.DurationLong
import scala.util.Random

import io.circe.parser.decode
import org.apache.pekko.actor.typed.ActorRef
import org.apache.pekko.http.scaladsl.model.ws.{BinaryMessage, Message, TextMessage}
import org.apache.pekko.stream.stage.{GraphStageWithMaterializedValue, InHandler, TimerGraphStageLogic}
import org.apache.pekko.stream.{Attributes, Inlet, SinkShape}
import org.apache.pekko.util.ByteString
import stt.Config
import stt.protocol.{Protocol, StartMessage}

final case class Batch(
    data: Array[Byte],
    length: Int,
    oldestSeq: Long,
    newestSeq: Long,
    oldestReceivedAtNanos: Long,
    newestReceivedAtNanos: Long
):
  def frames: Int = length / Protocol.FrameBytes

object Batch:

  /** Joins batches (oldest first) with one copy; a single batch is returned as is. */
  def concat(batches: List[Batch]): Batch = batches match
    case single :: Nil => single
    case _ =>
      val merged = new Array[Byte](batches.map(_.length).sum)
      batches.foldLeft(0) { (offset, b) =>
        System.arraycopy(b.data, 0, merged, offset, b.length)
        offset + b.length
      }: Unit
      val (first, last) = (batches.head, batches.last)
      Batch(
        merged,
        merged.length,
        first.oldestSeq,
        last.newestSeq,
        first.oldestReceivedAtNanos,
        last.newestReceivedAtNanos
      )

/** Validates inbound messages and appends PCM frames to the session's batch in-stream; the session actor gets one
  * message per flush tick. The materialized value attaches the session actor.
  */
final class FrameBatcher(config: Config)
    extends GraphStageWithMaterializedValue[SinkShape[Message], FrameBatcher.Handle]:
  import FrameBatcher.*

  private val in = Inlet[Message]("FrameBatcher.in")
  override val shape: SinkShape[Message] = SinkShape(in)

  override def createLogicAndMaterializedValue(attrs: Attributes) =
    val logic = Logic()
    (logic, logic)

  final private class Logic extends TimerGraphStageLogic(shape) with InHandler with Handle:
    @volatile private var session: ActorRef[SessionActor.Command] = null
    private val buffered = AtomicInteger()
    private var started = false
    private var closed = false
    private var seq = 0L
    private var buf: Array[Byte] = Array.emptyByteArray
    private var len = 0
    private var oldestSeq = 0L
    private var oldestAt = 0L
    private var newestAt = 0L
    private var expectedFlushNanos = 0L

    setHandler(in, this)

    override def attach(ref: ActorRef[SessionActor.Command]): Unit = session = ref
    override def bufferedFrames: Int = buffered.get

    override def preStart(): Unit = pull(in)

    // `SttWebSocket` delivers every message `Strict`, fragmented ones included.
    override def onPush(): Unit =
      grab(in) match
        case t: TextMessage.Strict => onText(t.text)
        case b: BinaryMessage.Strict => onBinary(b.data)
        case _: TextMessage => close(Protocol.CloseProtocolError, Protocol.ReasonNeedStart)
        case _: BinaryMessage => close(Protocol.CloseUnsupportedData, Protocol.ReasonBadFrameSize)
      pull(in)

    private def onText(text: String): Unit =
      if closed then ()
      else if started then close(Protocol.CloseProtocolError, Protocol.ReasonTextAfterStart)
      else if decode[StartMessage](text).isLeft then close(Protocol.CloseProtocolError, Protocol.ReasonNeedStart)
      else
        started = true
        buf = newBuffer()
        val jitter = (Random.nextDouble() * config.flushPhaseJitter.toNanos.toDouble).toLong
        val initial = (config.flushInterval.toNanos + jitter).nanos
        expectedFlushNanos = System.nanoTime() + initial.toNanos
        scheduleAtFixedRate(FlushKey, initial, config.flushInterval)

    private def onBinary(data: ByteString): Unit =
      if closed then ()
      else if !started then close(Protocol.CloseProtocolError, Protocol.ReasonNeedStart)
      else if data.size != Protocol.FrameBytes then close(Protocol.CloseUnsupportedData, Protocol.ReasonBadFrameSize)
      else
        if len == buf.length then buf = Arrays.copyOf(buf, buf.length * 2)
        val now = System.nanoTime()
        seq += 1
        if len == 0 then
          oldestSeq = seq
          oldestAt = now
        newestAt = now
        data.copyToArray(buf, len, Protocol.FrameBytes): Unit
        len += Protocol.FrameBytes
        buffered.lazySet(len / Protocol.FrameBytes)

    override protected def onTimer(timerKey: Any): Unit =
      val batch =
        if len == 0 then None
        else
          val b = Batch(buf, len, oldestSeq, seq, oldestAt, newestAt)
          buf = newBuffer()
          len = 0
          buffered.lazySet(0)
          Some(b)
      session ! SessionActor.Flush(batch, expectedFlushNanos)
      expectedFlushNanos += config.flushInterval.toNanos

    private def close(code: Int, reason: String): Unit =
      if !closed then
        closed = true
        cancelTimer(FlushKey)
        session ! SessionActor.CloseRequested(code, reason)

object FrameBatcher:

  trait Handle:
    def attach(session: ActorRef[SessionActor.Command]): Unit

    /** Frames received since the last tick; read by the actor for `gateway_buffer_frames`. */
    def bufferedFrames: Int

  private case object FlushKey
  private def newBuffer(): Array[Byte] = new Array[Byte](64 * Protocol.FrameBytes)

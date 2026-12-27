package stt.session

import scala.concurrent.ExecutionContext
import scala.util.{Failure, Success}

import io.circe.syntax.*
import org.apache.pekko.actor.typed.scaladsl.{ActorContext, Behaviors}
import org.apache.pekko.actor.typed.{Behavior, PostStop}
import stt.Config
import stt.inference.{InferenceClient, InferenceFailure}
import stt.protocol.*

/** Per-connection actor; the mailbox enforces one in-flight inference request per connection. */
object SessionActor:

  sealed trait Command

  /** One per flush tick from `FrameBatcher`: the frames received since the previous tick and the tick's due time. */
  final case class Flush(batch: Option[Batch], dueAtNanos: Long) extends Command

  final case class CloseRequested(code: Int, reason: String) extends Command

  case object WsClosed extends Command

  final private[session] case class InferenceSucceeded(infer: InferResponse, ctx: BatchContext) extends Command

  final private[session] case class InferenceFailed(err: InferenceFailure, ctx: BatchContext) extends Command

  final private[session] case class BatchContext(
      oldestSeq: Long,
      newestSeq: Long,
      frames: Int,
      bodyBytes: Int,
      flushLatenessMs: Double,
      startedAtNanos: Long,
      oldestReceivedAtNanos: Long,
      newestReceivedAtNanos: Long
  )

  def apply(
      config: Config,
      inference: InferenceClient,
      outbox: SessionOutbox,
      stageFrames: () => Int = () => 0
  ): Behavior[Command] =
    Behaviors.setup(context => new SessionActor(context, config, inference, outbox, stageFrames).behavior)

final private class SessionActor(
    context: ActorContext[SessionActor.Command],
    config: Config,
    inference: InferenceClient,
    outbox: SessionOutbox,
    stageFrames: () => Int
):

  import SessionActor.*

  private given ExecutionContext = context.executionContext

  private var inflight: Boolean = false
  // Batches handed over while a request was in flight, newest first; sent as one at the next free tick.
  private var pending: List[Batch] = Nil

  // Envelope refused by a full outbound buffer; `inflight` stays true until it is accepted.
  private var pendingOutbound: Option[String] = None

  def behavior: Behavior[Command] = Behaviors
    .receiveMessage[Command] {
      case Flush(batch, dueAtNanos) => onFlush(batch, dueAtNanos)
      case InferenceSucceeded(infer, ctx) => onInferenceSucceeded(infer, ctx)
      case InferenceFailed(err, ctx) => onInferenceFailed(err, ctx)
      case CloseRequested(code, reason) =>
        outbox.close(code, reason)
        Behaviors.stopped
      case WsClosed => Behaviors.stopped
    }
    .receiveSignal { case (_, PostStop) =>
      outbox.complete()
      Behaviors.same
    }

  private def onFlush(batch: Option[Batch], dueAtNanos: Long): Behavior[Command] =
    val flushLatenessMs = elapsedMs(System.nanoTime(), dueAtNanos)
    pendingOutbound.foreach { payload =>
      if outbox.sendText(payload) then
        pendingOutbound = None
        inflight = false
    }

    batch.foreach(b => pending = b :: pending)
    if !inflight && pending.nonEmpty then dispatch(Batch.concat(pending.reverse), flushLatenessMs)
    Behaviors.same

  private def dispatch(batch: Batch, flushLatenessMs: Double): Unit =
    inflight = true
    pending = Nil
    val ctx = BatchContext(
      oldestSeq = batch.oldestSeq,
      newestSeq = batch.newestSeq,
      frames = batch.frames,
      bodyBytes = batch.length,
      flushLatenessMs = flushLatenessMs,
      startedAtNanos = System.nanoTime(),
      oldestReceivedAtNanos = batch.oldestReceivedAtNanos,
      newestReceivedAtNanos = batch.newestReceivedAtNanos
    )

    context.pipeToSelf(inference.infer(batch.data, batch.length, config.cpuPasses)) {
      case Success(infer) => InferenceSucceeded(infer, ctx)
      case Failure(f: InferenceFailure) => InferenceFailed(f, ctx)
      case Failure(other) =>
        InferenceFailed(
          InferenceFailure(
            stage = ErrorStage.InferenceRequest,
            kind = ErrorKind.ConnectionReset,
            detail = Option(other.getMessage).getOrElse(other.getClass.getSimpleName),
            status = None,
            retryable = true,
            cause = Some(other)
          ),
          ctx
        )
    }

  private def onInferenceSucceeded(infer: InferResponse, ctx: BatchContext): Behavior[Command] =
    val partial = PartialMessage.of(
      infer = infer,
      oldestSeq = ctx.oldestSeq,
      newestSeq = ctx.newestSeq,
      frames = ctx.frames,
      cpuPasses = config.cpuPasses,
      modelDelayMs = config.modelDelayMs,
      flushLatenessMs = ctx.flushLatenessMs
    )
    enqueue(partial.asJson.noSpaces)
    Behaviors.same

  private def onInferenceFailed(err: InferenceFailure, ctx: BatchContext): Behavior[Command] =
    val now = System.nanoTime()
    val errMsg = ErrorMessage(
      `type` = Protocol.ErrorType,
      stage = err.stage,
      kind = err.kind,
      message = err.detail,
      oldestFrameSeq = ctx.oldestSeq,
      newestFrameSeq = ctx.newestSeq,
      frames = ctx.frames,
      audioBytes = ctx.bodyBytes,
      oldestAgeMs = elapsedMs(now, ctx.oldestReceivedAtNanos),
      newestAgeMs = elapsedMs(now, ctx.newestReceivedAtNanos),
      flushLatenessMs = ctx.flushLatenessMs,
      inferenceElapsedMs = Some(elapsedMs(now, ctx.startedAtNanos)),
      inflightGatewayBatches = 1,
      gatewayBufferFrames = pending.map(_.frames).sum + stageFrames(),
      inferenceStatus = err.status,
      retryable = err.retryable
    )
    enqueue(errMsg.asJson.noSpaces)
    Behaviors.same

  private def enqueue(payload: String): Unit =
    if outbox.sendText(payload) then inflight = false
    else pendingOutbound = Some(payload)

  private def elapsedMs(nowNanos: Long, earlierNanos: Long): Double =
    math.max(0L, nowNanos - earlierNanos) / 1_000_000.0

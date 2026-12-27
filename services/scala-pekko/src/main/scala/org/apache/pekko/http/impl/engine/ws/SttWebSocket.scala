package org.apache.pekko.http.impl.engine.ws

import scala.concurrent.duration.{DurationInt, FiniteDuration}

import org.apache.pekko.NotUsed
import org.apache.pekko.event.LoggingAdapter
import org.apache.pekko.http.impl.engine.ws.FrameHandler.*
import org.apache.pekko.http.scaladsl.model.HttpResponse
import org.apache.pekko.http.scaladsl.model.ws.{
  BinaryMessage,
  Message,
  PeerClosedConnectionException,
  TextMessage,
  WebSocketUpgrade
}
import org.apache.pekko.http.scaladsl.settings.WebSocketSettings
import org.apache.pekko.stream.scaladsl.{BidiFlow, Flow, GraphDSL, Source}
import org.apache.pekko.stream.stage.{GraphStage, GraphStageLogic, InHandler, OutHandler, TimerGraphStageLogic}
import org.apache.pekko.stream.{Attributes, BidiShape, FanInShape3, FanOutShape2, FlowShape, Inlet, Outlet}
import org.apache.pekko.util.ByteString
import stt.session.CloseIntent

/** Pekko's WebSocket stack with two changes, so it relies on Pekko HTTP internals and lives in this package; re-run
  * `ServerSpec` on any Pekko HTTP bump. (1) The outbound close frame carries the 1002/1003 code recorded in
  * `CloseIntent`; Pekko's message API only emits 1000/1011. (2) The message layer is `WebSocket.messageAPI` from
  * pekko-http 1.3.0 (`http-core/.../impl/engine/ws/WebSocket.scala`) with `prepareMessages` replaced by
  * `CollectStrict`: every message is delivered `Strict`, without Pekko's two substreams and two timers per message.
  * `settings` must be the `ServerSettings.websocketSettings` the listener was bound with.
  */
object SttWebSocket:

  private val CloseTimeout = 3.seconds

  def handleMessages(
      upgrade: WebSocketUpgrade,
      handler: Flow[Message, Message, Any],
      closeIntent: CloseIntent,
      settings: WebSocketSettings,
      log: LoggingAdapter
  ): HttpResponse =
    upgrade match
      case lowLevel: UpgradeToWebSocketLowLevel =>
        val stack = WebSocket
          .masking(serverSide = true, settings.randomFactory)
          .atop(WebSocket.frameHandling(serverSide = true, CloseTimeout, log))
          .atop(WebSocket.periodicKeepAlive(settings))
          .atop(messageApi)
        lowLevel.handleFrames(closeCodeLayer(closeIntent).atop(stack).join(handler))
      case other =>
        // No fallback to `other.handleMessages`: that would quietly close every protocol error with 1000.
        val msg = s"Pekko WebSocketUpgrade is ${other.getClass.getName}, not UpgradeToWebSocketLowLevel; " +
          "the 1002/1003 close-code stage cannot be installed (Pekko HTTP internals changed — re-check SttWebSocket)"
        log.error(msg)
        throw IllegalStateException(msg)

  private def closeCodeLayer(closeIntent: CloseIntent)
      : BidiFlow[FrameEvent, FrameEvent, FrameEvent, FrameEvent, NotUsed] =
    BidiFlow.fromFlows(
      Flow[FrameEvent],
      Flow[FrameEvent].map {
        case start: FrameStart if start.header.opcode == Protocol.Opcode.Close && closeIntent.code != 0 =>
          FrameEvent.closeFrame(closeIntent.code, closeIntent.reason)
        case other => other
      }
    )

  private def messageApi: BidiFlow[Output, Message, Message, FrameOutHandler.Input, NotUsed] =
    BidiFlow.fromGraph(GraphDSL.create() { implicit b =>
      import GraphDSL.Implicits.*
      val split = b.add(BypassRouter)
      val merge = b.add(BypassMerge)
      val collect = b.add(CollectStrict)
      val render = b.add(MessageToFrameRenderer.create(serverSide = true).via(LiftCompletions))
      split.out1 ~> collect.in
      render.out ~> merge.in1
      split.out0 ~> merge.in0
      Source.tick(CloseTimeout, CloseTimeout, WebSocket.Tick) ~> merge.in2
      BidiShape(split.in, collect.out, render.in, merge.out)
    })

  /** `PrepareForUserHandler` plus message assembly: data parts are joined into one `Strict` message. Assembly is
    * bounded: a binary message past 640 bytes or a text message past `MaxTextChars` is handed on at once (the session
    * rejects it, 1003 / 1002) and its remaining parts are dropped; a message unfinished after `AssemblyTimeout` is
    * replaced by an empty `Streamed` one, which the session rejects with the code `toStrict`'s timeout used to give.
    */
  private object CollectStrict extends GraphStage[FlowShape[MessagePart, Message]]:
    private val in = Inlet[MessagePart]("CollectStrict.in")
    private val out = Outlet[Message]("CollectStrict.out")
    override val shape: FlowShape[MessagePart, Message] = FlowShape(in, out)

    override def createLogic(attrs: Attributes): GraphStageLogic = new TimerGraphStageLogic(shape) with InHandler
      with OutHandler:
      private var binary = ByteString.empty
      private var text = ""
      private var isText = false
      private var inMessage = false
      private var discarding = false

      override def onPush(): Unit = grab(in) match
        case part: MessageDataPart if discarding =>
          if part.last then discarding = false
          inMessage = !part.last
          pull(in)
        case BinaryMessagePart(data, last) =>
          binary = if inMessage then binary ++ data else data
          assemble(last, binary.size > stt.protocol.Protocol.FrameBytes, BinaryMessage.Strict(binary))
        case TextMessagePart(data, last) =>
          text = if inMessage then text + data else data
          isText = true
          assemble(last, text.length > MaxTextChars, TextMessage.Strict(""))
          if last then text = ""
        case PeerClosed(code, reason) =>
          if code.exists(Protocol.CloseCodes.isError) then failStage(PeerClosedConnectionException(code.get, reason))
          else if inMessage then failStage(ProtocolException("Truncated message, peer closed connection mid-message."))
          else completeStage()
        case ActivelyCloseWithCode(code, _) =>
          if code.exists(Protocol.CloseCodes.isError) then
            failStage(ProtocolException(s"Closing with error code ${code.getOrElse(0)}"))
          else failStage(IllegalStateException("Regular close from FrameHandler is unexpected"))
        case _ => pull(in)

      private def assemble(last: Boolean, oversized: Boolean, rejected: => Message): Unit =
        if last then
          cancelTimer(AssemblyTimeout)
          inMessage = false
          push(out, if isText then TextMessage.Strict(text) else BinaryMessage.Strict(binary))
          isText = false
        else if oversized then reject(rejected)
        else
          if !inMessage then scheduleOnce(AssemblyTimeout, AssemblyTimeout.limit)
          inMessage = true
          pull(in)

      private def reject(message: Message): Unit =
        cancelTimer(AssemblyTimeout)
        inMessage = true
        discarding = true
        isText = false
        binary = ByteString.empty
        text = ""
        emit(out, message)

      override protected def onTimer(key: Any): Unit =
        if inMessage && !discarding then
          reject(if isText then TextMessage.Streamed(Source.empty) else BinaryMessage.Streamed(Source.empty))

      override def onPull(): Unit = if !hasBeenPulled(in) then pull(in)
      setHandlers(in, out, this)

  private val MaxTextChars = 4096

  private case object AssemblyTimeout:
    val limit: FiniteDuration = 5.seconds

  private object BypassRouter extends GraphStage[FanOutShape2[Output, BypassEvent, MessagePart]]:
    private val in = Inlet[Output]("BypassRouter.in")
    private val bypassOut = Outlet[BypassEvent]("BypassRouter.bypassOut")
    private val messageOut = Outlet[MessagePart]("BypassRouter.messageOut")
    override val shape: FanOutShape2[Output, BypassEvent, MessagePart] = FanOutShape2(in, bypassOut, messageOut)

    override def createLogic(attrs: Attributes): GraphStageLogic = new GraphStageLogic(shape) with InHandler:
      private val pullIn = () => tryPull(in)
      override def onPush(): Unit = grab(in) match
        case b: (BypassEvent & MessagePart) => emit(bypassOut, b, () => emit(messageOut, b, pullIn))
        case b: BypassEvent => emit(bypassOut, b, pullIn)
        case m: MessagePart => emit(messageOut, m, pullIn)
      override def preStart(): Unit = pullIn()
      setHandler(in, this)
      setHandler(bypassOut, eagerTerminateOutput)
      setHandler(messageOut, ignoreTerminateOutput)

  private object BypassMerge extends GraphStage[FanInShape3[BypassEvent, AnyRef, WebSocket.Tick.type, AnyRef]]:
    private val bypassIn = Inlet[BypassEvent]("BypassMerge.bypassIn")
    private val messageIn = Inlet[AnyRef]("BypassMerge.messageIn")
    private val tickIn = Inlet[WebSocket.Tick.type]("BypassMerge.tickIn")
    private val out = Outlet[AnyRef]("BypassMerge.out")

    override val shape: FanInShape3[BypassEvent, AnyRef, WebSocket.Tick.type, AnyRef] =
      FanInShape3(bypassIn, messageIn, tickIn, out)

    override def createLogic(attrs: Attributes): GraphStageLogic = new GraphStageLogic(shape):
      final class PassAlong[T <: AnyRef](from: Inlet[T]) extends InHandler with (() => Unit):
        override def apply(): Unit = tryPull(from)
        override def onPush(): Unit = emit(out, grab(from), this)
        override def onUpstreamFinish(): Unit = if isClosed(bypassIn) && isClosed(messageIn) then completeStage()
      override def preStart(): Unit =
        pull(bypassIn)
        pull(messageIn)
        pull(tickIn)
      setHandler(bypassIn, new PassAlong(bypassIn))
      setHandler(messageIn, new PassAlong(messageIn))
      passAlong(tickIn, out, doFinish = false, doFail = false)
      setHandler(out, eagerTerminateOutput)

  private object LiftCompletions extends GraphStage[FlowShape[FrameStart, AnyRef]]:
    private val in = Inlet[FrameStart]("LiftCompletions.in")
    private val out = Outlet[AnyRef]("LiftCompletions.out")
    override val shape: FlowShape[FrameStart, AnyRef] = FlowShape(in, out)

    override def createLogic(attrs: Attributes): GraphStageLogic = new GraphStageLogic(shape) with InHandler
      with OutHandler:
      override def onPull(): Unit = pull(in)
      override def onPush(): Unit = push(out, grab(in))
      override def onUpstreamFinish(): Unit = emit(out, UserHandlerCompleted, () => completeStage())
      override def onUpstreamFailure(ex: Throwable): Unit = emit(out, UserHandlerErredOut(ex), () => completeStage())
      setHandlers(in, out, this)

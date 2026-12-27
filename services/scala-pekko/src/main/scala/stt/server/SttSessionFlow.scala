package stt.server

import java.util.UUID

import scala.concurrent.ExecutionContext

import org.apache.pekko.actor.typed.{ActorRef, ActorSystem}
import org.apache.pekko.http.scaladsl.model.ws.Message
import org.apache.pekko.stream.scaladsl.{Flow, Keep, Sink, Source}
import stt.Config
import stt.inference.InferenceClient
import stt.session.{CloseIntent, FrameBatcher, SessionActor, SessionOutbox}

object SttSessionFlow:

  def create(
      config: Config,
      inference: InferenceClient,
      closeIntent: CloseIntent
  )(using system: ActorSystem[?]): Flow[Message, Message, ActorRef[SessionActor.Command]] =
    Flow
      .fromSinkAndSourceCoupledMat(
        Sink.fromGraph(FrameBatcher(config)),
        Source.queue[Message](config.partialChannelDepth)
      )(Keep.both)
      .mapMaterializedValue { (stage, queue) =>
        val outbox = SessionOutbox.messageQueue(queue, closeIntent)
        val session = system.systemActorOf(
          SessionActor(config, inference, outbox, () => stage.bufferedFrames),
          "session-" + UUID.randomUUID()
        )
        stage.attach(session)
        session
      }
      .watchTermination() { (session, termination) =>
        termination.onComplete(_ => session ! SessionActor.WsClosed)(using ExecutionContext.parasitic)
        session
      }

package stt.session

import org.apache.pekko.http.scaladsl.model.ws.{Message, TextMessage}
import org.apache.pekko.stream.{BoundedSourceQueue, QueueOfferResult}

trait SessionOutbox:

  /** Returns `false` only when the outbound buffer is full; the caller must retry, not drop. */
  def sendText(payload: String): Boolean
  def close(code: Int, reason: String): Unit
  def complete(): Unit

/** Close code and reason for an explicit close; `code == 0` means normal 1000. */
final class CloseIntent:
  @volatile private var closeCode: Int = 0
  @volatile private var closeReason: String = ""

  def set(code: Int, reason: String): Unit =
    closeReason = reason
    closeCode = code

  def code: Int = closeCode
  def reason: String = closeReason

object SessionOutbox:

  def messageQueue(queue: BoundedSourceQueue[Message], closeIntent: CloseIntent): SessionOutbox = new SessionOutbox:
    private var closed = false

    override def sendText(payload: String): Boolean =
      closed || (queue.offer(TextMessage.Strict(payload)) ne QueueOfferResult.Dropped)

    override def close(code: Int, reason: String): Unit =
      if !closed then closeIntent.set(code, reason)
      complete()

    override def complete(): Unit =
      if !closed then
        closed = true
        try queue.complete(): Unit
        catch case _: IllegalStateException => ()

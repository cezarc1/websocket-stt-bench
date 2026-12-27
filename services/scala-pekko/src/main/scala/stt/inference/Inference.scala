package stt.inference

import java.net.URI
import java.net.http.{HttpClient, HttpRequest, HttpResponse}
import java.nio.charset.StandardCharsets
import java.time.Duration as JDuration
import java.util.concurrent.{Executors, TimeoutException}

import scala.concurrent.duration.FiniteDuration
import scala.concurrent.{ExecutionContext, Future}
import scala.jdk.FutureConverters.*
import scala.util.{Failure, Success, Try}

import io.circe.parser.decode
import stt.protocol.{ErrorKind, ErrorStage, InferResponse}

final case class InferenceFailure(
    stage: ErrorStage,
    kind: ErrorKind,
    detail: String,
    status: Option[Int],
    retryable: Boolean,
    cause: Option[Throwable] = None
) extends RuntimeException(detail, cause.orNull)

trait InferenceClient:
  def infer(body: Array[Byte], length: Int, cpuPasses: Int)(using ec: ExecutionContext): Future[InferResponse]

/** One JDK client. Its exchange work, including the blocking host lookup each request makes, runs on one dedicated
  * thread so a slow resolver never stalls the Pekko dispatcher; the response is decoded on the caller's
  * `ExecutionContext` (the session actor's dispatcher). Over `http://` the JDK reaches HTTP/2 only through an h2c
  * Upgrade, which the inference server never accepts, so the client is pinned to HTTP/1.1.
  */
final class JdkHttpInferenceClient(baseUrl: String, timeout: FiniteDuration) extends InferenceClient:

  private val endpoint: URI = URI.create(baseUrl + "/infer")
  private val timeoutJ: JDuration = JDuration.ofMillis(timeout.toMillis)

  private val client: HttpClient = HttpClient
    .newBuilder()
    .version(HttpClient.Version.HTTP_1_1)
    .connectTimeout(timeoutJ)
    .executor(Executors.newSingleThreadExecutor(Thread.ofPlatform().name("inference-http").daemon().factory()))
    .build()

  override def infer(body: Array[Byte], length: Int, cpuPasses: Int)(using
      ec: ExecutionContext
  ): Future[InferResponse] =
    val request = HttpRequest
      .newBuilder(endpoint)
      .timeout(timeoutJ)
      .header("x-cpu-passes", cpuPasses.toString)
      .POST(HttpRequest.BodyPublishers.ofByteArray(body, 0, length))
      .build()

    client
      .sendAsync(request, HttpResponse.BodyHandlers.ofByteArray())
      .asScala
      .transform {
        case Success(response) => parse(response)
        case Failure(t) => Failure(classifyRequest(t))
      }

  private def parse(response: HttpResponse[Array[Byte]]): Try[InferResponse] =
    val status = response.statusCode
    if status < 200 || status >= 300 then Failure(classifyStatus(status))
    else
      decode[InferResponse](String(response.body, StandardCharsets.UTF_8)).left.map { err =>
        InferenceFailure(
          stage = ErrorStage.InferenceResponseParse,
          kind = ErrorKind.ParseError,
          detail = err.getMessage,
          status = Some(status),
          retryable = false,
          cause = Some(err)
        )
      }.toTry

  private def classifyStatus(code: Int): InferenceFailure =
    val is429 = code == 429
    InferenceFailure(
      stage = ErrorStage.InferenceRequest,
      kind = if is429 then ErrorKind.Http429 else ErrorKind.Http5xx,
      detail = s"inference returned status $code",
      status = Some(code),
      retryable = is429 || (code >= 500 && code < 600)
    )

  private def classifyRequest(err: Throwable): InferenceFailure =
    val kind = if isTimeout(err) then ErrorKind.Timeout else ErrorKind.ConnectionReset
    InferenceFailure(
      stage = ErrorStage.InferenceRequest,
      kind = kind,
      detail = Option(err.getMessage).getOrElse(err.getClass.getSimpleName),
      status = None,
      retryable = true,
      cause = Some(err)
    )

  private def isTimeout(err: Throwable): Boolean =
    Iterator
      .iterate(err)(_.getCause)
      .takeWhile(_ != null)
      .exists {
        case _: TimeoutException => true
        case _: java.net.http.HttpTimeoutException => true
        case _: java.net.SocketTimeoutException => true
        case s: java.net.SocketException if Option(s.getMessage).exists(_.toLowerCase.contains("timed out")) => true
        case _ => false
      }

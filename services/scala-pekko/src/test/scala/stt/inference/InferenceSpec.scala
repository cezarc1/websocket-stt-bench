package stt.inference

import java.util.concurrent.Executors

import scala.concurrent.duration.{DurationInt, FiniteDuration}
import scala.concurrent.{Await, ExecutionContext, Future, Promise}

import munit.FunSuite
import org.apache.pekko.actor.testkit.typed.scaladsl.ActorTestKit
import org.apache.pekko.actor.typed.ActorSystem
import org.apache.pekko.http.scaladsl.Http
import org.apache.pekko.http.scaladsl.model.{ContentTypes, HttpEntity, HttpProtocols}
import org.apache.pekko.http.scaladsl.server.Directives.*
import stt.protocol.{ErrorKind, InferResponse}

final class InferenceSpec extends FunSuite:

  private val testKit = ActorTestKit("inference-spec")
  private given system: ActorSystem[Nothing] = testKit.system

  override def afterAll(): Unit = testKit.shutdownTestKit()

  // Echoes what the client sent so the test sees the body length, header and protocol version.
  private lazy val port: Int =
    val route = path("infer") {
      (post & extractRequest & headerValueByName("x-cpu-passes")) { (req, passes) =>
        entity(as[Array[Byte]]) { body =>
          val samples = if req.protocol == HttpProtocols.`HTTP/1.1` then body.length / 2 else -1
          complete(
            HttpEntity(
              ContentTypes.`application/json`,
              s"""{"rms":0.5,"zero_crossings":$passes,"checksum":7,"samples":$samples,"transcript":"x",""" +
                s""""audio_bytes":${body.length}}"""
            )
          )
        }
      }
    } ~ pathPrefix("down")(complete(503 -> "down")) ~ pathPrefix("slow") {
      onSuccess(org.apache.pekko.pattern.after(1.second)(Future.successful(()))(using system))(complete("late"))
    }
    Await.result(Http().newServerAt("127.0.0.1", 0).bind(route), 5.seconds).localAddress.getPort

  private def client(path: String = "", timeout: FiniteDuration = 2.seconds) =
    JdkHttpInferenceClient(s"http://127.0.0.1:$port$path", timeout)

  private def kindOf(f: Future[InferResponse]): Option[ErrorKind] =
    Await.ready(f, 5.seconds).value.get.failed.toOption.collect { case e: InferenceFailure => e.kind }

  test("posts only the first `length` bytes over HTTP/1.1 and decodes the reply on the caller's ExecutionContext") {
    val decoder = Executors.newSingleThreadExecutor(Thread.ofPlatform().name("decode-ec").factory())
    given ExecutionContext = ExecutionContext.fromExecutor(decoder)
    val body = new Array[Byte](64 * 640)
    val reply = client().infer(body, 3 * 640, cpuPasses = 4)
    val completedOn = Promise[String]()
    reply.onComplete(_ => completedOn.success(Thread.currentThread.getName): Unit)(using ExecutionContext.parasitic)
    assertEquals(Await.result(reply, 5.seconds), InferResponse(0.5, 4L, 7L, 960L, "x", 1920L))
    assertEquals(Await.result(completedOn.future, 1.second), "decode-ec")
    decoder.shutdown()
  }

  test("a reply slower than the timeout maps to timeout; a refused connection maps to connection_reset") {
    given ExecutionContext = system.executionContext
    assertEquals(kindOf(client("/slow", 200.millis).infer(new Array[Byte](640), 640, 4)), Some(ErrorKind.Timeout))
    val closed = Await.result(Http().newServerAt("127.0.0.1", 0).bind(complete("x")), 5.seconds)
    Await.result(closed.unbind(), 5.seconds): Unit
    val refused = JdkHttpInferenceClient(s"http://127.0.0.1:${closed.localAddress.getPort}", 2.seconds)
    assertEquals(kindOf(refused.infer(new Array[Byte](640), 640, 4)), Some(ErrorKind.ConnectionReset))
  }

  test("non-2xx status becomes a classified InferenceFailure") {
    given ExecutionContext = system.executionContext
    assertEquals(kindOf(client("/down").infer(new Array[Byte](640), 640, 4)), Some(ErrorKind.Http5xx))
  }

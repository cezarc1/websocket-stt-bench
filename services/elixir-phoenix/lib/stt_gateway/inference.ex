defmodule SttGateway.Inference do
  @moduledoc false

  alias SttGateway.ErrorTypes
  alias SttGateway.Inference.Errors
  alias SttGateway.Inference.Request

  require Logger

  @type partial_context :: %{
          oldest_seq: non_neg_integer(),
          newest_seq: non_neg_integer(),
          frames: non_neg_integer(),
          flush_lateness_ms: float(),
          oldest_received_at_us: integer(),
          newest_received_at_us: integer()
        }

  @type inference_result :: %{
          rms: float(),
          zero_crossings: non_neg_integer(),
          checksum: non_neg_integer(),
          samples: non_neg_integer(),
          transcript: String.t(),
          audio_bytes: non_neg_integer()
        }

  @type result :: {:ok, inference_result()} | {:error, ErrorTypes.error_payload()}

  @receive_timeout_ms 2_000
  @backstop_timeout_ms 10_000

  @doc "Finch receive_timeout: the bound on one healthy in-flight request."
  @spec receive_timeout_ms() :: pos_integer()
  def receive_timeout_ms, do: @receive_timeout_ms

  @doc "The POST /infer request, built once; each flush only sets the body."
  @spec template(String.t(), integer()) :: Finch.Request.t()
  def template(inference_url, cpu_passes) do
    Finch.build(:post, inference_url <> "/infer", [
      {"x-cpu-passes", Integer.to_string(cpu_passes)}
    ])
  end

  @spec request_async(Request.t()) :: :ok
  def request_async(%Request{} = request) do
    Task.start(fn -> run(request) end)
    :ok
  end

  @spec run(Request.t()) :: :ok
  defp run(%Request{} = req) do
    request = %{req.template | body: req.body}
    started_at = System.monotonic_time(:microsecond)
    result = call_inference(request, req.finch_name, started_at)
    send(req.caller, {:compute_finished, result, req.context})
    :ok
  end

  # `busy?` is only cleared by :compute_finished, so `run/1` must report on every path.
  @spec call_inference(Finch.Request.t(), atom(), integer()) :: result()
  defp call_inference(request, finch_name, started_at) do
    case safe_request(request, finch_name) do
      {:ok, %Finch.Response{status: 200, body: body}} ->
        decode_body(body, started_at)

      {:ok, %Finch.Response{status: status}} ->
        Logger.warning("inference returned status #{status}")
        {:error, Errors.status_error(status, elapsed_ms_since(started_at))}

      {:error, error} ->
        Logger.warning("inference call failed: #{inspect(error)}")
        {:error, Errors.transport_error(error, elapsed_ms_since(started_at))}

      {:crashed, message} ->
        Logger.warning(message)

        {:error, Errors.crashed(message, elapsed_ms_since(started_at))}
    end
  end

  # Not `Finch.request/3`: its HTTP/2 pool never replies to the blocking call when
  # receive_timeout fires mid-body, hanging the task. `async_request` reports by message.
  @spec safe_request(Finch.Request.t(), atom()) ::
          {:ok, Finch.Response.t()} | {:error, Exception.t()} | {:crashed, String.t()}
  defp safe_request(request, finch_name) do
    ref = Finch.async_request(request, finch_name, receive_timeout: @receive_timeout_ms)
    await_response(ref, 0, [])
  catch
    kind, reason ->
      {:crashed, "inference request crashed: " <> Exception.format_banner(kind, reason)}
  end

  @spec await_response(Finch.request_ref(), non_neg_integer(), iodata()) ::
          {:ok, Finch.Response.t()} | {:error, Exception.t()}
  defp await_response(ref, status, body) do
    receive do
      {^ref, {:status, status}} -> await_response(ref, status, body)
      {^ref, {:headers, _headers}} -> await_response(ref, status, body)
      {^ref, {:data, data}} -> await_response(ref, status, [body | data])
      {^ref, :done} -> {:ok, %Finch.Response{status: status, body: IO.iodata_to_binary(body)}}
      {^ref, {:error, error}} -> {:error, error}
    after
      # Backstop for a request whose pool died.
      @backstop_timeout_ms ->
        cancel(ref)
        {:error, %Mint.TransportError{reason: :timeout}}
    end
  end

  # A disconnected pool answers the cancel with an error tuple that Finch raises as MatchError.
  @spec cancel(Finch.request_ref()) :: :ok
  defp cancel(ref) do
    Finch.cancel_async_request(ref)
  catch
    _kind, _reason -> :ok
  end

  @spec decode_body(binary(), integer()) :: result()
  defp decode_body(body, started_at) do
    case JSON.decode(body) do
      {:ok, decoded} when is_map(decoded) ->
        {:ok, build_result(decoded)}

      {:ok, other} ->
        message = "inference response is not a JSON object: #{inspect(other, limit: 5)}"
        Logger.warning(message)

        {:error, Errors.parse_error(message, elapsed_ms_since(started_at))}

      {:error, decode_error} ->
        Logger.warning("inference response decode failed: #{inspect(decode_error)}")

        {:error, Errors.parse_error(inspect(decode_error), elapsed_ms_since(started_at))}
    end
  end

  @spec build_result(map()) :: inference_result()
  defp build_result(decoded) do
    %{
      rms: decoded["rms"],
      zero_crossings: decoded["zero_crossings"],
      checksum: decoded["checksum"],
      samples: decoded["samples"],
      transcript: decoded["transcript"],
      audio_bytes: decoded["audio_bytes"]
    }
  end

  @spec elapsed_ms_since(integer()) :: float()
  defp elapsed_ms_since(started_at_us) do
    (System.monotonic_time(:microsecond) - started_at_us) / 1000.0
  end
end

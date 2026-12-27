defmodule SttGateway.Inference.Errors do
  @moduledoc false

  alias SttGateway.ErrorTypes

  @spec crashed(String.t(), float()) :: ErrorTypes.error_payload()
  def crashed(message, elapsed_ms) do
    make_error_payload(:inference_request, :connection_reset, message, nil, elapsed_ms, true)
  end

  @spec parse_error(String.t(), float()) :: ErrorTypes.error_payload()
  def parse_error(message, elapsed_ms) do
    make_error_payload(:inference_response_parse, :parse_error, message, 200, elapsed_ms, false)
  end

  @spec status_error(non_neg_integer(), float()) :: ErrorTypes.error_payload()
  def status_error(status, elapsed_ms) do
    {kind, retryable} =
      cond do
        status == 429 -> {:http_429, true}
        status in 500..599 -> {:http_5xx, true}
        true -> {:http_5xx, false}
      end

    make_error_payload(
      :inference_request,
      kind,
      "inference returned status #{status}",
      status,
      elapsed_ms,
      retryable
    )
  end

  @spec transport_error(term(), float()) :: ErrorTypes.error_payload()
  def transport_error(error, elapsed_ms) do
    {kind, message} =
      case error do
        %Mint.TransportError{reason: :timeout} -> {:timeout, "inference request timed out"}
        %Finch.Error{reason: :request_timeout} -> {:timeout, "inference request timed out"}
        _ -> {:connection_reset, inspect(error)}
      end

    make_error_payload(:inference_request, kind, message, nil, elapsed_ms, true)
  end

  @spec make_error_payload(
          ErrorTypes.stage(),
          ErrorTypes.kind(),
          String.t(),
          non_neg_integer() | nil,
          float(),
          boolean()
        ) :: ErrorTypes.error_payload()
  defp make_error_payload(stage, kind, message, inference_status, elapsed_ms, retryable) do
    %{
      stage: stage,
      kind: kind,
      message: message,
      inference_status: inference_status,
      inference_elapsed_ms: elapsed_ms,
      retryable: retryable
    }
  end
end

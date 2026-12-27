defmodule SttGateway.ErrorTypes do
  @moduledoc false

  @type stage :: :inference_request | :inference_response_parse

  @type kind ::
          :timeout
          | :http_5xx
          | :http_429
          | :connection_reset
          | :parse_error

  @type error_payload :: %{
          stage: stage(),
          kind: kind(),
          message: String.t(),
          inference_status: non_neg_integer() | nil,
          inference_elapsed_ms: float() | nil,
          retryable: boolean()
        }
end

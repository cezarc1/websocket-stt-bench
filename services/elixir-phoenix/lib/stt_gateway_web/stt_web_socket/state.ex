defmodule SttGatewayWeb.SttWebSocket.State do
  @moduledoc false

  @type t :: %__MODULE__{
          seq: non_neg_integer(),
          pcm: binary(),
          buffered: non_neg_integer(),
          oldest_at_us: integer() | nil,
          newest_at_us: integer() | nil,
          max_buffered_frames: pos_integer(),
          cpu_passes: non_neg_integer(),
          model_delay_ms: non_neg_integer(),
          flush_interval_ms: pos_integer(),
          flush_phase_jitter_ms: non_neg_integer(),
          next_due_us: integer() | nil,
          busy?: boolean(),
          infer_request: Finch.Request.t() | nil,
          finch_name: atom()
        }

  defstruct seq: 0,
            pcm: <<>>,
            buffered: 0,
            oldest_at_us: nil,
            newest_at_us: nil,
            max_buffered_frames: 300,
            cpu_passes: 0,
            model_delay_ms: 0,
            flush_interval_ms: 1_000,
            flush_phase_jitter_ms: 0,
            next_due_us: nil,
            busy?: false,
            infer_request: nil,
            finch_name: nil
end

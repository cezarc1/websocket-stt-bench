defmodule SttGateway.Config do
  @moduledoc false

  @default_flush_interval_ms 1_000
  @default_cpu_passes 4
  @default_model_delay_ms 75
  @default_flush_phase_jitter_ms 0
  @default_inference_url "http://inference-server:9000"
  @default_finch_pool_count 512
  @finch_names for i <- 1..32, do: Module.concat(SttGateway, "Finch#{i}")

  @type t :: %{
          flush_interval_ms: pos_integer(),
          flush_phase_jitter_ms: integer(),
          cpu_passes: integer(),
          model_delay_ms: integer(),
          inference_url: String.t(),
          finch_pool_count: pos_integer(),
          finch_names: tuple(),
          infer_request: Finch.Request.t()
        }

  @spec load!() :: t()
  def load! do
    settings = %{
      flush_interval_ms: max(env("FLUSH_INTERVAL_MS", @default_flush_interval_ms, &int!/1), 1),
      flush_phase_jitter_ms:
        env("FLUSH_PHASE_JITTER_MS", @default_flush_phase_jitter_ms, &int!/1),
      cpu_passes: env("CPU_PASSES", @default_cpu_passes, &int!/1),
      model_delay_ms: env("MODEL_DELAY_MS", @default_model_delay_ms, &int!/1),
      inference_url:
        String.trim_trailing(System.get_env("INFERENCE_URL") || @default_inference_url, "/"),
      finch_pool_count: env("FINCH_POOL_COUNT", @default_finch_pool_count, &positive_or_default/1)
    }

    settings =
      Map.merge(settings, %{
        finch_names: @finch_names |> Enum.take(settings.finch_pool_count) |> List.to_tuple(),
        infer_request: SttGateway.Inference.template(settings.inference_url, settings.cpu_passes)
      })

    Application.put_env(:stt_gateway, :settings, settings)
    settings
  end

  @spec get() :: t()
  def get, do: Application.fetch_env!(:stt_gateway, :settings)

  @spec env(String.t(), integer(), (String.t() -> integer() | :default)) :: integer()
  defp env(name, default, convert) do
    case System.get_env(name) do
      nil -> default
      value -> with :default <- convert.(value), do: default
    end
  end

  defp int!(value), do: String.to_integer(value)

  defp positive_or_default(value) do
    case Integer.parse(value) do
      {parsed, ""} when parsed > 0 -> parsed
      _ -> :default
    end
  end
end

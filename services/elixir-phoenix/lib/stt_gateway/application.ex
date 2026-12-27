defmodule SttGateway.Application do
  @moduledoc false

  use Application

  @impl true
  def start(_type, _args) do
    settings = SttGateway.Config.load!()

    SttGateway.RuntimeVersions.assert!(settings.inference_url, settings.finch_pool_count)

    # Sessions are spread over several Finch instances so a pool lookup scans a few
    # pools, not all of them; one pool is one HTTP/2 connection.
    names = Tuple.to_list(settings.finch_names)
    per_instance = ceil(settings.finch_pool_count / length(names))

    finches =
      for name <- names do
        Supervisor.child_spec(
          {Finch,
           name: name,
           pools: %{
             default: [
               protocols: [:http2],
               size: 1,
               count: per_instance,
               conn_opts: [transport_opts: [timeout: 1_000]]
             ]
           }},
          id: name
        )
      end

    opts = [strategy: :one_for_one, name: SttGateway.Supervisor]

    # Handlers are all attached by now; persisting moves the per-event lookup off ETS.
    with {:ok, _pid} = started <-
           Supervisor.start_link(Enum.concat(finches, [SttGatewayWeb.Endpoint]), opts) do
      :telemetry.persist()
      started
    end
  end

  @impl true
  def config_change(changed, _new, removed) do
    SttGatewayWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end

import Config

config :stt_gateway, SttGatewayWeb.Endpoint,
  http: [port: String.to_integer(System.get_env("PORT") || "4000")]

if config_env() == :prod do
  config :logger, level: :info
end

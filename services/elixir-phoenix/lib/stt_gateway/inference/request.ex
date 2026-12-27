defmodule SttGateway.Inference.Request do
  @moduledoc false

  @enforce_keys [:body, :context, :caller, :template, :finch_name]
  defstruct [:body, :context, :caller, :template, :finch_name]

  @type t :: %__MODULE__{
          body: binary(),
          context: SttGateway.Inference.partial_context(),
          caller: pid(),
          template: Finch.Request.t(),
          finch_name: atom()
        }
end

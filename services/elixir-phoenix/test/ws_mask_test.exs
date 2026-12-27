defmodule SttGatewayWeb.WsMaskTest do
  use ExUnit.Case, async: true

  alias Bandit.PrimitiveOps.WebSocket

  test "matches Bandit's default ws_mask byte for byte" do
    masks = [0, 0xFFFFFFFF | for(_ <- 1..20, do: :rand.uniform(0x100000000) - 1)]

    for len <- Enum.to_list(0..9) ++ [125, 126, 640, 65_536], mask <- masks do
      payload = :rand.bytes(len)

      assert SttGatewayWeb.WsMask.ws_mask(payload, mask) ==
               WebSocket.ws_mask(payload, mask)
    end
  end
end

defmodule SttGatewayWeb.WsMask do
  @moduledoc false
  # Bandit's ws_mask/2 XORs 4 bytes per call; this does 32, then 4, then the tail.

  @behaviour Bandit.PrimitiveOps.WebSocket

  import Bitwise

  @impl true
  @spec ws_mask(binary(), 0..0xFFFFFFFF) :: binary()
  def ws_mask(payload, mask)
      when is_binary(payload) and is_integer(mask) and mask >= 0 and mask <= 0xFFFFFFFF,
      do: mask(<<>>, payload, mask)

  defp mask(acc, <<a::32, b::32, c::32, d::32, e::32, f::32, g::32, h::32, rest::binary>>, m) do
    mask(
      <<acc::binary, bxor(a, m)::32, bxor(b, m)::32, bxor(c, m)::32, bxor(d, m)::32,
        bxor(e, m)::32, bxor(f, m)::32, bxor(g, m)::32, bxor(h, m)::32>>,
      rest,
      m
    )
  end

  defp mask(acc, <<a::32, rest::binary>>, m), do: mask(<<acc::binary, bxor(a, m)::32>>, rest, m)
  defp mask(acc, <<>>, _m), do: acc

  defp mask(acc, tail, m) do
    bits = bit_size(tail)
    <<tail_mask::size(bits), _::bits>> = <<m::32>>
    <<t::size(bits)>> = tail
    <<acc::binary, bxor(t, tail_mask)::size(bits)>>
  end
end

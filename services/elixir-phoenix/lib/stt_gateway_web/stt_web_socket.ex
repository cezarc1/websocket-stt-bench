defmodule SttGatewayWeb.SttWebSocket do
  @moduledoc false

  @behaviour WebSock

  alias SttGateway.Inference.Request
  alias SttGateway.Protocol.ErrorMessage
  alias SttGateway.Protocol.PartialMessage
  alias SttGateway.Protocol.StartMessage
  alias SttGatewayWeb.SttWebSocket.State

  @frame_bytes 640
  @close_protocol_error 1002
  @close_unsupported_data 1003
  @close_try_again_later 1013
  @frame_ms 20

  @type ws_in :: {binary(), [opcode: :text | :binary]}
  @type close_payload :: {non_neg_integer(), binary()}

  @spec init(list()) :: {:ok, State.t()}
  @impl true
  def init(_opts) do
    settings = SttGateway.Config.get()
    names = settings.finch_names

    {:ok,
     %State{
       cpu_passes: settings.cpu_passes,
       model_delay_ms: settings.model_delay_ms,
       flush_interval_ms: settings.flush_interval_ms,
       flush_phase_jitter_ms: settings.flush_phase_jitter_ms,
       max_buffered_frames:
         max_buffered_frames(
           settings.flush_interval_ms,
           settings.flush_phase_jitter_ms,
           SttGateway.Inference.receive_timeout_ms()
         ),
       infer_request: settings.infer_request,
       finch_name: elem(names, :erlang.phash2(self(), tuple_size(names)))
     }}
  end

  @spec handle_in(ws_in(), State.t()) ::
          {:ok, State.t()} | {:stop, :normal, close_payload(), State.t()}
  @impl true
  def handle_in({payload, [opcode: :text]}, %State{next_due_us: nil} = state) do
    case StartMessage.from_json(payload) do
      {:ok, %StartMessage{}} ->
        initial_delay_ms = state.flush_interval_ms + jitter_offset_ms(state.flush_phase_jitter_ms)
        next_due_us = System.monotonic_time(:microsecond) + initial_delay_ms * 1000
        Process.send_after(self(), :flush, initial_delay_ms)
        {:ok, %{state | next_due_us: next_due_us}}

      :error ->
        close(state, @close_protocol_error, "first message must be start")
    end
  end

  @impl true
  def handle_in({_payload, [opcode: :text]}, state),
    do: close(state, @close_protocol_error, "expected binary PCM frames after start")

  @impl true
  def handle_in({_payload, [opcode: :binary]}, %State{next_due_us: nil} = state),
    do: close(state, @close_protocol_error, "first message must be start")

  @impl true
  def handle_in({payload, [opcode: :binary]}, %State{buffered: 0} = state)
      when byte_size(payload) == @frame_bytes do
    now_us = System.monotonic_time(:microsecond)

    {:ok,
     %{
       state
       | seq: state.seq + 1,
         pcm: payload,
         buffered: 1,
         oldest_at_us: now_us,
         newest_at_us: now_us
     }}
  end

  @impl true
  def handle_in(
        {payload, [opcode: :binary]},
        %State{buffered: buffered, max_buffered_frames: max_buffered} = state
      )
      when byte_size(payload) == @frame_bytes and buffered < max_buffered do
    {:ok,
     %{
       state
       | seq: state.seq + 1,
         pcm: <<state.pcm::binary, payload::binary>>,
         buffered: buffered + 1,
         newest_at_us: System.monotonic_time(:microsecond)
     }}
  end

  @impl true
  def handle_in({payload, [opcode: :binary]}, state)
      when byte_size(payload) == @frame_bytes,
      do: close(state, @close_try_again_later, "gateway overloaded: frame backlog limit exceeded")

  @impl true
  def handle_in({_payload, [opcode: :binary]}, state),
    do: close(state, @close_unsupported_data, "expected 640 byte PCM frame")

  @spec handle_info(:flush, State.t()) :: {:ok, State.t()}
  @impl true
  def handle_info(:flush, state) do
    now_us = System.monotonic_time(:microsecond)
    next_due_us = state.next_due_us + state.flush_interval_ms * 1000
    Process.send_after(self(), :flush, max(div(next_due_us - now_us, 1000), 0))
    flush_lateness_ms = max(now_us - state.next_due_us, 0) / 1000.0
    do_flush(state, next_due_us, flush_lateness_ms)
  end

  @spec handle_info({:compute_finished, SttGateway.Inference.result(), map()}, State.t()) ::
          {:ok, State.t()} | {:push, {:text, binary()}, State.t()}
  @impl true
  def handle_info({:compute_finished, {:ok, result}, context}, state) do
    full_context =
      Map.merge(context, %{
        cpu_passes: state.cpu_passes,
        model_delay_ms: state.model_delay_ms,
        inflight_model_jobs: 0
      })

    payload =
      result
      |> PartialMessage.new!(full_context)
      |> JSON.encode!()

    {:push, {:text, payload}, %{state | busy?: false}}
  end

  @impl true
  def handle_info({:compute_finished, {:error, error_payload}, context}, state) do
    now_us = System.monotonic_time(:microsecond)
    audio_bytes = context.frames * @frame_bytes

    payload =
      ErrorMessage.new!(%{
        stage: error_payload.stage,
        kind: error_payload.kind,
        message: error_payload.message,
        oldest_frame_seq: context.oldest_seq,
        newest_frame_seq: context.newest_seq,
        frames: context.frames,
        audio_bytes: audio_bytes,
        oldest_age_ms: (now_us - context.oldest_received_at_us) / 1000.0,
        newest_age_ms: (now_us - context.newest_received_at_us) / 1000.0,
        flush_lateness_ms: context.flush_lateness_ms,
        inference_elapsed_ms: error_payload.inference_elapsed_ms,
        inflight_gateway_batches: 1,
        gateway_buffer_frames: state.buffered,
        inference_status: error_payload.inference_status,
        retryable: error_payload.retryable
      })
      |> JSON.encode!()

    {:push, {:text, payload}, %{state | busy?: false}}
  end

  @spec do_flush(State.t(), integer(), float()) :: {:ok, State.t()}
  defp do_flush(%State{buffered: 0} = state, next_due_us, _lateness),
    do: {:ok, %{state | next_due_us: next_due_us}}

  defp do_flush(%State{busy?: true} = state, next_due_us, _lateness),
    do: {:ok, %{state | next_due_us: next_due_us}}

  defp do_flush(state, next_due_us, flush_lateness_ms) do
    SttGateway.Inference.request_async(%Request{
      body: state.pcm,
      context: %{
        oldest_seq: state.seq - state.buffered + 1,
        newest_seq: state.seq,
        frames: state.buffered,
        flush_lateness_ms: flush_lateness_ms,
        oldest_received_at_us: state.oldest_at_us,
        newest_received_at_us: state.newest_at_us
      },
      caller: self(),
      template: state.infer_request,
      finch_name: state.finch_name
    })

    {:ok, %{state | pcm: <<>>, buffered: 0, next_due_us: next_due_us, busy?: true}}
  end

  @doc """
  Per-session backlog cap, derived from the timeouts so it never fires for a
  session whose requests finish (even by timing out). Frames only pile up while
  a flush waits: before the first flush (one interval plus the phase jitter),
  or while the single in-flight request runs, which Finch's receive_timeout
  bounds, plus up to one interval until the next tick takes them. The longest
  healthy wait is max(interval + jitter, receive_timeout + interval) = 3 s =
  150 frames at the defaults; the cap is twice that (300 frames, 6 s, ~190 KiB)
  so a scheduler stall of another full wait still passes. Only a session whose
  flushes have stalled (gateway overloaded, requests queued in the Finch pools)
  reaches it; it is closed with 1013 rather than buffering until the VM is
  OOM-killed. Frames are never dropped silently: the close tells the client its
  unreported tail was abandoned.
  """
  @spec max_buffered_frames(pos_integer(), non_neg_integer(), pos_integer()) :: pos_integer()
  def max_buffered_frames(flush_interval_ms, flush_phase_jitter_ms, receive_timeout_ms) do
    longest_wait_ms =
      max(flush_interval_ms + flush_phase_jitter_ms, receive_timeout_ms + flush_interval_ms)

    2 * ceil(longest_wait_ms / @frame_ms)
  end

  @spec terminate(term(), State.t()) :: :ok
  @impl true
  def terminate(_reason, _state), do: :ok

  @spec jitter_offset_ms(non_neg_integer()) :: non_neg_integer()
  defp jitter_offset_ms(0), do: 0
  defp jitter_offset_ms(max_ms), do: :rand.uniform(max_ms + 1) - 1

  @spec close(State.t(), non_neg_integer(), binary()) ::
          {:stop, :normal, close_payload(), State.t()}
  defp close(state, code, reason), do: {:stop, :normal, {code, reason}, state}
end

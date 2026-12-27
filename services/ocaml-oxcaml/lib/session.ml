open! Core
open! Async

type t =
  { config : Config.t
  ; inference : Inference.t
  ; diagnostics : Diagnostics.t
  ; session_id : int
  ; inf_conn : Inference.conn
  ; outbound : string Pipe.Writer.t
  ; buffer : Frame_buffer.t
  ; mutable seq : int
  ; cap_mvar : Inflight_capability.t Mvar.Read_write.t
  }

let create ~config ~inference ~diagnostics ~session_id ~outbound =
  let cap_mvar = Mvar.create () in
  Mvar.set cap_mvar (Inflight_capability.create_for_session ());
  { config
  ; inference
  ; diagnostics
  ; session_id
  ; inf_conn = Inference.create_conn ()
  ; outbound
  ; buffer = Frame_buffer.create ()
  ; seq = 0
  ; cap_mvar
  }
;;

let close_unsupported_data = 1003

let on_binary (t : t) buf ~pos ~len ~mask_pos =
  if len <> Protocol.frame_bytes
  then close_unsupported_data
  else (
    t.seq <- t.seq + 1;
    Diagnostics.record_binary_frame
      t.diagnostics
      ~session_id:t.session_id
      ~seq:t.seq
      ~bytes:len;
    Frame_buffer.push
      t.buffer
      ~seq:t.seq
      ~received_at:(Time_ns.now ())
      buf
      ~pos
      ~len
      ~mask_pos;
    0)
;;

let jittered_start t =
  let jitter_ms =
    if t.config.flush_phase_jitter_ms <= 0
    then 0.0
    else (
      let r = Random.float 1.0 in
      Float.of_int t.config.flush_phase_jitter_ms *. r)
  in
  Time_ns.add
    (Time_ns.now ())
    (Time_ns.Span.of_ms (Float.of_int t.config.flush_interval_ms +. jitter_ms))
;;

let ms_since (t_ns : Time_ns.t) = Time_ns.diff (Time_ns.now ()) t_ns |> Time_ns.Span.to_ms

let finish_span t metric ~trace_args timing =
  Diagnostics.finish_timing
    t.diagnostics
    metric
    ~trace_tid:t.session_id
    ~trace_args
    timing
;;

let serialize t to_string value =
  let timing = Diagnostics.start_timing t.diagnostics Diagnostics.Serialization in
  let payload = to_string value in
  Diagnostics.finish_timing
    t.diagnostics
    Diagnostics.Serialization
    ~trace_tid:t.session_id
    ~trace_args:[ Diagnostics.Int_arg ("bytes", String.length payload) ]
    timing;
  payload
;;

let emit t s =
  if Pipe.is_closed t.outbound
  then return ()
  else (
    let timing = Diagnostics.start_timing t.diagnostics Diagnostics.Outbound_write in
    let%map () = Pipe.write t.outbound s in
    finish_span
      t
      Diagnostics.Outbound_write
      ~trace_args:[ Diagnostics.Int_arg ("bytes", String.length s) ]
      timing)
;;

let batch_args (d : Frame_buffer.drained) =
  [ Diagnostics.Int_arg ("frames", d.frame_count)
  ; Diagnostics.Int_arg ("bytes", d.body_len)
  ; Diagnostics.Int_arg ("oldest_seq", d.oldest_seq)
  ; Diagnostics.Int_arg ("newest_seq", d.newest_seq)
  ]
;;

let emit_result
  t
  ~(d : Frame_buffer.drained)
  ~flush_lateness_ms
  ~inference_elapsed_ms
  outcome
  =
  match (outcome : Inference.outcome).result with
  | Ok infer ->
    let partial =
      Envelope.partial
        ~infer
        ~oldest_seq:d.oldest_seq
        ~newest_seq:d.newest_seq
        ~frame_count:d.frame_count
        ~flush_lateness_ms
        ~cpu_passes:t.config.cpu_passes
        ~model_delay_ms:t.config.model_delay_ms
    in
    emit t (serialize t Protocol.Partial.to_string partial)
  | Error err ->
    Log.Global.error
      "inference error stage=%s kind=%s status=%s msg=%s"
      (Protocol.Error_stage.to_wire err.stage)
      (Protocol.Error_kind.to_wire err.kind)
      (Option.value_map err.status ~default:"-" ~f:Int.to_string)
      err.message;
    let envelope =
      Envelope.error
        ~err
        ~oldest_seq:d.oldest_seq
        ~newest_seq:d.newest_seq
        ~frame_count:d.frame_count
        ~audio_bytes:d.body_len
        ~oldest_age_ms:(ms_since d.oldest_received_at)
        ~newest_age_ms:(ms_since d.newest_received_at)
        ~flush_lateness_ms
        ~inference_elapsed_ms
        ~gateway_buffer_frames:(Frame_buffer.length t.buffer)
    in
    emit t (serialize t Protocol.Error.to_string envelope)
;;

let perform_flush t ~expected_at =
  Diagnostics.record_flush_tick t.diagnostics;
  let flush_timing = Diagnostics.start_timing t.diagnostics Diagnostics.Flush_cycle in
  let now = Time_ns.now () in
  let flush_lateness_ms =
    Float.max 0.0 (Time_ns.diff now expected_at |> Time_ns.Span.to_ms)
  in
  let buffer_frames_before = Frame_buffer.length t.buffer in
  let flush_args ~status extra =
    [ Diagnostics.Int_arg ("session_id", t.session_id)
    ; Diagnostics.String_arg ("status", status)
    ; Diagnostics.Int_arg ("buffer_frames_before", buffer_frames_before)
    ; Diagnostics.Float_arg ("flush_lateness_ms", flush_lateness_ms)
    ]
    @ extra
  in
  let finish_flush ~status extra =
    finish_span
      t
      Diagnostics.Flush_cycle
      ~trace_args:(flush_args ~status extra)
      flush_timing
  in
  let instant name ~status extra =
    Diagnostics.record_trace_instant
      t.diagnostics
      ~name
      ~trace_tid:t.session_id
      ~trace_args:(flush_args ~status extra)
  in
  let counter name args =
    Diagnostics.record_trace_counter
      t.diagnostics
      ~name
      ~trace_tid:t.session_id
      ~trace_args:(Diagnostics.Int_arg ("session_id", t.session_id) :: args)
  in
  instant "flush_tick" ~status:"tick" [];
  counter "buffer_frames" [ Diagnostics.Int_arg ("frames", buffer_frames_before) ];
  counter "flush_lateness_ms" [ Diagnostics.Float_arg ("ms", flush_lateness_ms) ];
  match Mvar.take_now t.cap_mvar with
  | None ->
    Diagnostics.record_flush_skip_inflight t.diagnostics;
    instant "flush_skip_inflight" ~status:"skip_inflight" [];
    finish_flush ~status:"skip_inflight" [];
    return ()
  | Some capability ->
    let drain_timing = Diagnostics.start_timing t.diagnostics Diagnostics.Drain in
    (match Frame_buffer.drain t.buffer with
     | None ->
       finish_span
         t
         Diagnostics.Drain
         ~trace_args:
           [ Diagnostics.Int_arg ("session_id", t.session_id)
           ; Diagnostics.Int_arg ("frames", 0)
           ; Diagnostics.Int_arg ("bytes", 0)
           ]
         drain_timing;
       Diagnostics.record_flush_skip_empty t.diagnostics;
       instant "flush_skip_empty" ~status:"skip_empty" [];
       Mvar.set t.cap_mvar capability;
       finish_flush ~status:"skip_empty" [];
       return ()
     | Some d ->
       finish_span
         t
         Diagnostics.Drain
         ~trace_args:(Diagnostics.Int_arg ("session_id", t.session_id) :: batch_args d)
         drain_timing;
       Diagnostics.record_batch t.diagnostics ~frames:d.frame_count ~bytes:d.body_len;
       instant "batch_ready" ~status:"batch" (batch_args d);
       let inference_start = Time_ns.now () in
       let inference_timing =
         Diagnostics.start_timing t.diagnostics Diagnostics.Inference
       in
       Inference.send
         ~trace_tid:t.session_id
         t.inference
         ~conn:t.inf_conn
         ~capability
         ~body:d.body
         ~body_len:d.body_len
       >>= fun outcome ->
       let inference_elapsed_ms = ms_since inference_start in
       finish_span
         t
         Diagnostics.Inference
         ~trace_args:
           [ Diagnostics.Int_arg ("frames", d.frame_count)
           ; Diagnostics.Int_arg ("bytes", d.body_len)
           ; Diagnostics.Int_arg ("oldest_seq", d.oldest_seq)
           ; Diagnostics.Int_arg ("newest_seq", d.newest_seq)
           ; Diagnostics.Float_arg ("flush_lateness_ms", flush_lateness_ms)
           ; Diagnostics.Float_arg ("elapsed_ms", inference_elapsed_ms)
           ]
         inference_timing;
       let%bind () = emit_result t ~d ~flush_lateness_ms ~inference_elapsed_ms outcome in
       Mvar.set t.cap_mvar (Inflight_capability.of_token outcome.token);
       finish_flush ~status:"sent" (batch_args d);
       return ())
;;

let run_flush_loop t =
  let start = jittered_start t in
  let step = Time_ns.Span.of_ms (Float.of_int t.config.flush_interval_ms) in
  let rec loop expected_at =
    let now = Time_ns.now () in
    let wait =
      let delta = Time_ns.diff expected_at now in
      if Time_ns.Span.( < ) delta Time_ns.Span.zero then Time_ns.Span.zero else delta
    in
    (* Wake on close too so teardown does not wait out a flush interval. *)
    let%bind () = Deferred.any_unit [ Clock_ns.after wait; Pipe.closed t.outbound ] in
    if Pipe.is_closed t.outbound
    then Inference.close_conn t.inf_conn
    else (
      let%bind () = perform_flush t ~expected_at in
      loop (Time_ns.add expected_at step))
  in
  loop start
;;

open! Core
open! Async

type t =
  { config : Config.t
  ; inference : Inference.t
  ; inf_conn : Inference.conn
  ; outbound : string Pipe.Writer.t
  ; buffer : Frame_buffer.t
  ; mutable seq : int
  }

let create ~config ~inference ~outbound =
  { config
  ; inference
  ; inf_conn = Inference.create_conn ()
  ; outbound
  ; buffer = Frame_buffer.create ()
  ; seq = 0
  }
;;

let close_unsupported_data = 1003

let on_binary (t : t) buf ~pos ~len ~mask_pos =
  if len <> Protocol.frame_bytes
  then close_unsupported_data
  else (
    t.seq <- t.seq + 1;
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

let build_partial
      ~(infer : Protocol.Infer_response.t)
      ~oldest_seq
      ~newest_seq
      ~frame_count
      ~flush_lateness_ms
      ~cpu_passes
      ~model_delay_ms
  : Protocol.Partial.t
  =
  { type_ = "partial"
  ; oldest_frame_seq = oldest_seq
  ; newest_frame_seq = newest_seq
  ; frames = frame_count
  ; rms = infer.rms
  ; zero_crossings = infer.zero_crossings
  ; checksum = infer.checksum
  ; samples = infer.samples
  ; transcript = infer.transcript
  ; audio_bytes = infer.audio_bytes
  ; cpu_passes
  ; model_delay_ms
  ; flush_lateness_ms
  ; inflight_model_jobs = 0
  }
;;

let build_error
      t
      ~(err : Inference.error)
      ~oldest_seq
      ~newest_seq
      ~frame_count
      ~audio_bytes
      ~oldest_age_ms
      ~newest_age_ms
      ~flush_lateness_ms
      ~inference_elapsed_ms
  : Protocol.Error.t
  =
  (* Parse errors are deterministic and never retried. [Inference] lumps non-200, non-429
     statuses into [Http_5xx], so the status decides retryability there. *)
  let retryable =
    match err.kind with
    | Protocol.Error_kind.Parse_error -> false
    | Timeout | Connection_reset | Http_429 -> true
    | Http_5xx ->
      (match err.status with
       | Some s -> s >= 500
       | None -> true)
  in
  { type_ = "error"
  ; stage = err.stage
  ; kind = err.kind
  ; message = err.message
  ; oldest_frame_seq = oldest_seq
  ; newest_frame_seq = newest_seq
  ; frames = frame_count
  ; audio_bytes
  ; oldest_age_ms
  ; newest_age_ms
  ; flush_lateness_ms
  ; inference_elapsed_ms = Some inference_elapsed_ms
  ; inflight_gateway_batches = 1
  ; gateway_buffer_frames = Frame_buffer.length t.buffer
  ; inference_status = err.status
  ; retryable
  }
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

let perform_flush t ~expected_at =
  let now = Time_ns.now () in
  let flush_lateness_ms =
    Float.max 0.0 (Time_ns.diff now expected_at |> Time_ns.Span.to_ms)
  in
  match Frame_buffer.drain t.buffer with
  | None -> return ()
  | Some d ->
    let emit s =
      if Pipe.is_closed t.outbound then return () else Pipe.write t.outbound s
    in
    let inference_start = Time_ns.now () in
    Inference.send t.inference ~conn:t.inf_conn ~body:d.body ~body_len:d.body_len
    >>= fun outcome ->
    let inference_elapsed_ms = ms_since inference_start in
    (match outcome.result with
     | Ok infer ->
       let partial =
         build_partial
           ~infer
           ~oldest_seq:d.oldest_seq
           ~newest_seq:d.newest_seq
           ~frame_count:d.frame_count
           ~flush_lateness_ms
           ~cpu_passes:t.config.cpu_passes
           ~model_delay_ms:t.config.model_delay_ms
       in
       emit (Protocol.Partial.to_string partial)
     | Error err ->
       Log.Global.error
         "inference error stage=%s kind=%s status=%s msg=%s"
         (Protocol.Error_stage.to_wire err.stage)
         (Protocol.Error_kind.to_wire err.kind)
         (Option.value_map err.status ~default:"-" ~f:Int.to_string)
         err.message;
       let envelope =
         build_error
           t
           ~err
           ~oldest_seq:d.oldest_seq
           ~newest_seq:d.newest_seq
           ~frame_count:d.frame_count
           ~audio_bytes:d.body_len
           ~oldest_age_ms:(ms_since d.oldest_received_at)
           ~newest_age_ms:(ms_since d.newest_received_at)
           ~flush_lateness_ms
           ~inference_elapsed_ms
       in
       emit (Protocol.Error.to_string envelope))
;;

let run_flush_loop t =
  let start = jittered_start t in
  let step = Time_ns.Span.of_ms (Float.of_int t.config.flush_interval_ms) in
  let rec loop expected_at =
    if Pipe.is_closed t.outbound
    then Inference.close_conn t.inf_conn
    else (
      let now = Time_ns.now () in
      let wait =
        let delta = Time_ns.diff expected_at now in
        if Time_ns.Span.( < ) delta Time_ns.Span.zero then Time_ns.Span.zero else delta
      in
      let%bind () = Deferred.any_unit [ Clock_ns.after wait; Pipe.closed t.outbound ] in
      (* Re-check after the sleep: a session closed mid-wait must not POST its leftover buffer. *)
      if Pipe.is_closed t.outbound
      then Inference.close_conn t.inf_conn
      else (
        let%bind () = perform_flush t ~expected_at in
        loop (Time_ns.add expected_at step)))
  in
  loop start
;;

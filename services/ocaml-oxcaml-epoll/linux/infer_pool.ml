open Types
open Conn_io
open Http_slot

let build_request (s : server) (slot : slot) body body_len =
  Dynbuf.clear slot.req;
  slot.req_pos <- 0;
  let header_len =
    Http_request.infer_header_len
      ~host:s.config.inference_host
      ~port:s.config.inference_port
      ~cpu_passes:s.config.cpu_passes
      ~body_len
  in
  Dynbuf.ensure slot.req (header_len + body_len);
  let wrote =
    Http_request.write_infer_header
      ~host:s.config.inference_host
      ~port:s.config.inference_port
      ~cpu_passes:s.config.cpu_passes
      ~body_len
      slot.req.data
      slot.req.len
  in
  slot.req.len <- slot.req.len + wrote;
  Dynbuf.append_bytes slot.req body 0 body_len
;;

let classify_status status =
  if status = 429
  then P.Http_429, true
  else if status >= 400 && status < 500
  then P.Http_4xx, false
  else P.Http_5xx, status >= 500
;;

let make_transport_error kind message elapsed_ms : P.error =
  { P.stage = P.Inference_request
  ; kind
  ; message
  ; oldest_frame_seq = 0
  ; newest_frame_seq = 0
  ; frames = 0
  ; audio_bytes = 0
  ; oldest_age_ms = 0.0
  ; newest_age_ms = 0.0
  ; flush_lateness_ms = 0.0
  ; inference_elapsed_ms = Some elapsed_ms
  ; inflight_gateway_batches = 1
  ; gateway_buffer_frames = 0
  ; inference_status = None
  ; retryable = true
  }
;;

let deliver_error (s : server) (c : conn) (p : pending) (err : P.error) =
  let now = now_ms () in
  let err =
    { err with
      P.oldest_frame_seq = p.oldest_seq
    ; newest_frame_seq = p.newest_seq
    ; frames = p.frames
    ; audio_bytes = p.audio_bytes
    ; oldest_age_ms = max 0.0 (now -. p.oldest_ms)
    ; newest_age_ms = max 0.0 (now -. p.newest_ms)
    ; flush_lateness_ms = p.flush_lateness_ms
    ; gateway_buffer_frames = c.batch_frames
    }
  in
  c.pending <- None;
  enqueue_error s c err
;;

let deliver_result (s : server) owner result =
  match Hashtbl.find_opt s.conns owner with
  | None -> ()
  | Some c ->
    c.slot <- -1;
    (match c.pending with
     | None -> ()
     | Some p ->
       c.pending <- None;
       (match result with
        | Ok (infer : P.infer_response) ->
          let partial : P.partial =
            { P.oldest_frame_seq = p.oldest_seq
            ; newest_frame_seq = p.newest_seq
            ; frames = p.frames
            ; rms = infer.rms
            ; zero_crossings = infer.zero_crossings
            ; checksum = infer.checksum
            ; samples = infer.samples
            ; transcript = infer.transcript
            ; audio_bytes = infer.audio_bytes
            ; cpu_passes = s.config.cpu_passes
            ; model_delay_ms = s.config.model_delay_ms
            ; flush_lateness_ms = p.flush_lateness_ms
            }
          in
          enqueue_partial s c partial
        | Error err -> deliver_error s c p err))
;;

let slot_done (s : server) (slot : slot) result =
  let owner = slot.owner in
  free_slot s slot;
  match owner with
  | None -> ()
  | Some owner -> deliver_result s owner result
;;

let retry_or_fail (s : server) (slot : slot) message =
  if not slot.retried
  then (
    slot.retried <- true;
    close_slot_fd s slot;
    slot.req_pos <- 0;
    Dynbuf.clear slot.resp;
    try connect_slot s slot with
    | Unix.Unix_error _ ->
      slot_done s slot (Error (make_transport_error P.Connection_reset message 0.0)))
  else (
    let elapsed = now_ms () -. slot.started_ms in
    close_slot_fd s slot;
    slot_done s slot (Error (make_transport_error P.Connection_reset message elapsed)))
;;

let response_parse_error (slot : slot) status message =
  { (make_transport_error P.Parse_error message (now_ms () -. slot.started_ms)) with
    P.stage = P.Inference_response_parse
  ; inference_status = Some status
  ; retryable = false
  }
;;

let http_status_error (slot : slot) status kind retryable =
  { (make_transport_error
       kind
       (Printf.sprintf "inference returned HTTP %d" status)
       (now_ms () -. slot.started_ms))
    with
    P.inference_status = Some status
  ; retryable
  }
;;

let complete_response
  (s : server)
  (slot : slot)
  status
  has_content_length
  body_pos
  body_len
  =
  if not has_content_length
  then (
    close_slot_fd s slot;
    slot_done
      s
      slot
      (Error
         (response_parse_error slot status "inference response missing Content-Length")))
  else if status < 200 || status >= 300
  then (
    let kind, retryable = classify_status status in
    close_slot_fd s slot;
    slot_done s slot (Error (http_status_error slot status kind retryable)))
  else (
    match P.infer_response_of_bytes slot.resp.data ~pos:body_pos ~len:body_len with
    | Ok infer -> slot_done s slot (Ok infer)
    | Error message -> slot_done s slot (Error (response_parse_error slot status message)))
;;

let drive_slot (s : server) (slot : slot) =
  match slot.fd, slot.state with
  | None, _ | _, Slot_idle -> ()
  | Some fd, Slot_connecting ->
    (match Unix.getsockopt_error fd with
     | None ->
       slot.state <- Slot_sending;
       register_slot s slot
     | Some err -> retry_or_fail s slot (Unix.error_message err))
  | Some fd, Slot_sending ->
    let rec loop () =
      if slot.req_pos >= slot.req.len
      then (
        slot.state <- Slot_receiving;
        register_slot s slot)
      else (
        match Unix.write fd slot.req.data slot.req_pos (slot.req.len - slot.req_pos) with
        | 0 -> retry_or_fail s slot "inference write returned zero"
        | n ->
          slot.req_pos <- slot.req_pos + n;
          loop ()
        | exception Unix.Unix_error ((Unix.EAGAIN | Unix.EWOULDBLOCK), _, _) ->
          register_slot s slot
        | exception Unix.Unix_error (Unix.EINTR, _, _) -> loop ()
        | exception Unix.Unix_error (_, name, msg) ->
          retry_or_fail s slot (name ^ ": " ^ msg))
    in
    loop ()
  | Some fd, Slot_receiving ->
    let rec loop () =
      match Unix.read fd slot.resp_scratch 0 (Bytes.length slot.resp_scratch) with
      | 0 -> retry_or_fail s slot "inference closed response"
      | n ->
        Dynbuf.append_bytes slot.resp slot.resp_scratch 0 n;
        (match parse_http_response slot.resp with
         | None -> loop ()
         | Some (status, has_content_length, body_pos, body_len) ->
           complete_response s slot status has_content_length body_pos body_len)
      | exception Unix.Unix_error ((Unix.EAGAIN | Unix.EWOULDBLOCK), _, _) ->
        register_slot s slot
      | exception Unix.Unix_error (Unix.EINTR, _, _) -> loop ()
      | exception Unix.Unix_error (_, name, msg) ->
        retry_or_fail s slot (name ^ ": " ^ msg)
    in
    loop ()
;;

let start_request (s : server) (c : conn) (p : pending) idx =
  let slot = s.slots.(idx) in
  slot.owner <- Some c.id;
  slot.started_ms <- p.started_ms;
  slot.retried <- false;
  Dynbuf.clear slot.resp;
  build_request s slot c.pcm.data c.pcm.len;
  Dynbuf.clear c.pcm;
  clear_batch c;
  c.pending <- Some p;
  c.slot <- idx;
  if slot.fd = None
  then (
    try connect_slot s slot with
    | Unix.Unix_error (_, name, msg) ->
      slot_done
        s
        slot
        (Error (make_transport_error P.Connection_reset (name ^ ": " ^ msg) 0.0)))
  else (
    slot.state <- Slot_sending;
    drive_slot s slot)
;;

(* A batch that waited for a slot also carries the frames that arrived meanwhile, and the
   wait counts as flush lateness and toward the request timeout. *)
let extend_waiting (c : conn) (p : pending) now =
  { p with
    newest_seq = c.batch_newest_seq
  ; newest_ms = c.batch_newest_ms
  ; frames = c.batch_frames
  ; audio_bytes = c.pcm.len
  ; flush_lateness_ms = p.flush_lateness_ms +. (now -. p.started_ms)
  }
;;

let rec serve_waiters (s : server) =
  if Int_stack.length s.free_slots > 0 && not (Queue.is_empty s.waiting)
  then (
    let id, gen = Queue.pop s.waiting in
    (match Hashtbl.find_opt s.conns id with
     | Some ({ queued = true; pending = Some p; _ } as c) when p.timeout_gen = gen ->
       c.queued <- false;
       (match Int_stack.pop s.free_slots with
        | Some idx -> start_request s c (extend_waiting c p (now_ms ())) idx
        | None -> ())
     | _ -> ());
    serve_waiters s)
;;

let submit_inference (s : server) (c : conn) (p : pending) =
  c.pending <- Some p;
  schedule_timeout s c p;
  serve_waiters s;
  match if Queue.is_empty s.waiting then Int_stack.pop s.free_slots else None with
  | Some idx -> start_request s c p idx
  | None ->
    c.queued <- true;
    Queue.push (c.id, p.timeout_gen) s.waiting
;;

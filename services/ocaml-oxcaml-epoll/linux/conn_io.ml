open Types

let conn_events (c : conn) =
  let read = if c.close_after_write || c.closed then 0 else Epoll.epollin in
  let write = if Outbuf.out_pending c.output then Epoll.epollout else 0 in
  read lor write lor Epoll.epollerr lor Epoll.epollhup
;;

let update_conn (s : server) (c : conn) =
  let events = conn_events c in
  if (not c.closed) && events <> c.events
  then (
    Epoll.mod_ s.epoll c.fd ~events ~token:(conn_token c.id);
    c.events <- events)
;;

let close_conn (s : server) (c : conn) =
  if not c.closed
  then (
    c.closed <- true;
    c.queued <- false;
    if c.slot >= 0
    then (
      let slot = s.slots.(c.slot) in
      Http_slot.close_slot_fd s slot;
      Http_slot.free_slot s slot;
      c.slot <- -1);
    epoll_del_quiet s c.fd;
    close_fd_quiet c.fd;
    Hashtbl.remove s.conns c.id)
;;

let write_conn (s : server) (c : conn) =
  let rec loop () =
    if not (Outbuf.out_pending c.output)
    then ()
    else (
      match
        Unix.write c.fd c.output.out c.output.out_pos (c.output.out_len - c.output.out_pos)
      with
      | 0 -> close_conn s c
      | n ->
        c.output.out_pos <- c.output.out_pos + n;
        loop ()
      | exception Unix.Unix_error ((Unix.EAGAIN | Unix.EWOULDBLOCK), _, _) -> ()
      | exception Unix.Unix_error (Unix.EINTR, _, _) -> loop ()
      | exception Unix.Unix_error _ -> close_conn s c)
  in
  if not c.closed then loop ();
  if not (Outbuf.out_pending c.output)
  then (
    c.output.out_pos <- 0;
    c.output.out_len <- 0;
    if c.close_after_write then close_conn s c else update_conn s c)
  else update_conn s c
;;

let enqueue_raw (s : server) (c : conn) payload =
  Outbuf.out_add_string c.output payload;
  write_conn s c
;;

let enqueue_final (s : server) (c : conn) payload =
  c.close_after_write <- true;
  enqueue_raw s c payload
;;

let enqueue_text (s : server) (c : conn) payload =
  Outbuf.out_add_ws_frame c.output Ws.Text payload;
  write_conn s c
;;

(* RFC 6455 5.5.1: no data frames after our Close frame. An inference result that lands
   while the close is still queued is dropped. *)
let enqueue_generated_text (s : server) (c : conn) write_payload =
  if not c.close_after_write
  then (
    Outbuf.out_add_text_generated c.output write_payload;
    write_conn s c)
;;

let enqueue_partial (s : server) (c : conn) partial =
  enqueue_generated_text s c (fun () -> P.write_partial_json c.writer partial)
;;

let enqueue_error (s : server) (c : conn) err =
  enqueue_generated_text s c (fun () -> P.write_error_json c.writer err)
;;

let enqueue_close (s : server) (c : conn) code =
  if not c.closed then enqueue_final s c (Ws.close ~code ())
;;

let read_scratch = Bytes.create 8192

let create_conn s fd =
  let jitter =
    if s.config.flush_phase_jitter_ms <= 0
    then 0.0
    else Random.float (float_of_int s.config.flush_phase_jitter_ms)
  in
  let id = s.next_conn_id in
  s.next_conn_id <- s.next_conn_id + 1;
  let output = Outbuf.create 1024 in
  let writer : Json_codec.json_writer =
    { add_string = (fun str -> Outbuf.out_add_string output str)
    ; add_char = (fun chr -> Outbuf.out_add_char output chr)
    }
  in
  { id
  ; fd
  ; input = Dynbuf.create 4096
  ; read_scratch
  ; output
  ; writer
  ; pcm = Dynbuf.create (64 * P.frame_bytes)
  ; batch_oldest_seq = 0
  ; batch_newest_seq = 0
  ; batch_oldest_ms = 0.0
  ; batch_newest_ms = 0.0
  ; batch_frames = 0
  ; seq = 0
  ; state = Handshake
  ; started = false
  ; next_flush_ms = now_ms () +. float_of_int s.config.flush_interval_ms +. jitter
  ; flush_gen = 0
  ; pending = None
  ; slot = -1
  ; queued = false
  ; events = 0
  ; timeout_gen = 0
  ; close_after_write = false
  ; closed = false
  }
;;

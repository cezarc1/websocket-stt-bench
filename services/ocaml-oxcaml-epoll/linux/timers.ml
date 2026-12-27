open Types
open Http_slot
open Infer_pool

let flush_conn (s : server) (c : conn) now =
  if c.closed || c.close_after_write
  then ()
  else (
    let expected = c.next_flush_ms in
    let flush_lateness_ms = max 0.0 (now -. expected) in
    c.next_flush_ms <- expected +. float_of_int s.config.flush_interval_ms;
    c.flush_gen <- c.flush_gen + 1;
    schedule_flush s c;
    match c.pending with
    | Some _ -> ()
    | None ->
      if c.batch_frames > 0
      then (
        let frames = c.batch_frames in
        let p =
          { oldest_seq = c.batch_oldest_seq
          ; newest_seq = c.batch_newest_seq
          ; oldest_ms = c.batch_oldest_ms
          ; newest_ms = c.batch_newest_ms
          ; frames
          ; audio_bytes = c.pcm.len
          ; flush_lateness_ms
          ; started_ms = now
          ; timeout_gen = c.timeout_gen + 1
          }
        in
        c.timeout_gen <- p.timeout_gen;
        submit_inference s c p))
;;

let timeout_conn (s : server) (c : conn) now gen =
  match c.pending with
  | None -> ()
  | Some p when p.timeout_gen <> gen -> ()
  | Some p ->
    let p =
      if c.queued
      then (
        c.queued <- false;
        let p = extend_waiting c p now in
        Dynbuf.clear c.pcm;
        clear_batch c;
        p)
      else p
    in
    if c.slot >= 0
    then (
      let slot = s.slots.(c.slot) in
      close_slot_fd s slot;
      free_slot s slot;
      c.slot <- -1);
    deliver_error
      s
      c
      p
      (make_transport_error P.Timeout "inference timed out" (now -. p.started_ms))
;;

let process_timers s =
  serve_waiters s;
  let now = now_ms () in
  let rec loop () =
    match Timer_heap.peek_at_ms s.timers with
    | None -> ()
    | Some at_ms when at_ms > now -> ()
    | Some _ ->
      if Timer_heap.pop_into s.timers s.timer_event
      then (
        (match Hashtbl.find_opt s.conns s.timer_event.token with
         | None -> ()
         | Some c ->
           if s.timer_event.kind = timer_flush && s.timer_event.gen = c.flush_gen
           then flush_conn s c now
           else if s.timer_event.kind = timer_timeout
           then timeout_conn s c now s.timer_event.gen);
        loop ())
  in
  loop ();
  serve_waiters s
;;

let next_timeout_ms s =
  match Timer_heap.peek_at_ms s.timers with
  | None -> 1000
  | Some at_ms ->
    let delta = at_ms -. now_ms () in
    if delta <= 0.0 then 0 else min 1000 (int_of_float (ceil delta))
;;

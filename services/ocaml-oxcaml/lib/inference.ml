open! Core
open! Async

let request_timeout = Time_ns.Span.of_ms 2000.

(* Async cannot cancel an in-flight request on timeout, so [send] bumps [epoch]; an
   abandoned request sees a stale epoch and must not touch [conn]. *)
type conn = Http1_client.conn

let create_conn = Http1_client.create_conn
let close_conn = Http1_client.close_conn

type t =
  { header_prefix : string
  ; where : Tcp.Where_to_connect.inet
  ; diagnostics : Diagnostics.t
  }

let create ?(diagnostics = Diagnostics.disabled) (config : Config.t) =
  { header_prefix =
      sprintf
        "POST /infer HTTP/1.1\r\n\
         Host: %s:%d\r\n\
         x-cpu-passes: %d\r\n\
         Content-Type: application/octet-stream\r\n"
        config.inference_host
        config.inference_port
        config.cpu_passes
  ; where =
      Tcp.Where_to_connect.of_host_and_port
        { Host_and_port.host = config.inference_host; port = config.inference_port }
  ; diagnostics
  }
;;

module Stage = Protocol.Error_stage
module Kind = Protocol.Error_kind

type error =
  { stage : Stage.t
  ; kind : Kind.t
  ; message : string
  ; status : int option
  }

type outcome =
  { result : (Protocol.Infer_response.t, error) Result.t
  ; token : Inflight_capability.Token.t
  }

let err ~stage ~kind ~message ~status = Error { stage; kind; message; status }

let parse_err message =
  err ~stage:Stage.Inference_response_parse ~kind:Kind.Parse_error ~message ~status:None
;;

let connection_reset message =
  err ~stage:Stage.Inference_request ~kind:Kind.Connection_reset ~message ~status:None
;;

let finish_span t metric ~trace_tid ~trace_args timing =
  Diagnostics.finish_timing t.diagnostics metric ~trace_tid ~trace_args timing
;;

let exchange t (reader, writer) ~trace_tid ~body ~body_len =
  let write_timing = Diagnostics.start_timing t.diagnostics Diagnostics.Inference_write in
  match%bind
    Monitor.try_with ~here:[%here] (fun () ->
      Http1_client.write_request writer ~header_prefix:t.header_prefix ~body ~body_len)
  with
  | Error _ ->
    finish_span
      t
      Diagnostics.Inference_write
      ~trace_tid
      ~trace_args:
        [ Diagnostics.Int_arg ("bytes", body_len); Diagnostics.Bool_arg ("retry", true) ]
      write_timing;
    return `Retry
  | Ok () ->
    finish_span
      t
      Diagnostics.Inference_write
      ~trace_tid
      ~trace_args:
        [ Diagnostics.Int_arg ("bytes", body_len); Diagnostics.Bool_arg ("retry", false) ]
      write_timing;
    let head_timing =
      Diagnostics.start_timing t.diagnostics Diagnostics.Inference_read_head
    in
    (match%bind Http1_client.read_response_head reader with
     | `Closed ->
       finish_span
         t
         Diagnostics.Inference_read_head
         ~trace_tid
         ~trace_args:[ Diagnostics.String_arg ("result", "closed") ]
         head_timing;
       return `Retry
     | `Bad_status line ->
       finish_span
         t
         Diagnostics.Inference_read_head
         ~trace_tid
         ~trace_args:[ Diagnostics.String_arg ("result", "bad_status") ]
         head_timing;
       return (`Done (parse_err (sprintf "bad status line: %s" line)))
     | `Chunked_unsupported ->
       finish_span
         t
         Diagnostics.Inference_read_head
         ~trace_tid
         ~trace_args:[ Diagnostics.String_arg ("result", "chunked_unsupported") ]
         head_timing;
       return (`Done (parse_err "chunked transfer-encoding not supported"))
     | `No_length ->
       finish_span
         t
         Diagnostics.Inference_read_head
         ~trace_tid
         ~trace_args:[ Diagnostics.String_arg ("result", "no_length") ]
         head_timing;
       return (`Done (parse_err "missing Content-Length"))
     | `Ok (status, len) ->
       finish_span
         t
         Diagnostics.Inference_read_head
         ~trace_tid
         ~trace_args:
           [ Diagnostics.String_arg ("result", "ok")
           ; Diagnostics.Int_arg ("status", status)
           ; Diagnostics.Int_arg ("bytes", len)
           ]
         head_timing;
       let body_timing =
         Diagnostics.start_timing t.diagnostics Diagnostics.Inference_read_body
       in
       (match%bind Http1_client.read_exact reader ~len with
        | None ->
          finish_span
            t
            Diagnostics.Inference_read_body
            ~trace_tid
            ~trace_args:
              [ Diagnostics.Int_arg ("status", status)
              ; Diagnostics.Int_arg ("bytes", len)
              ; Diagnostics.Bool_arg ("retry", true)
              ]
            body_timing;
          return `Retry
        | Some resp_body ->
          finish_span
            t
            Diagnostics.Inference_read_body
            ~trace_tid
            ~trace_args:
              [ Diagnostics.Int_arg ("status", status)
              ; Diagnostics.Int_arg ("bytes", len)
              ; Diagnostics.Bool_arg ("retry", false)
              ]
            body_timing;
          if status <> 200
          then
            return
              (`Done
                (err
                   ~stage:Stage.Inference_request
                   ~kind:(if status = 429 then Kind.Http_429 else Kind.Http_5xx)
                   ~message:(sprintf "inference returned HTTP %d" status)
                   ~status:(Some status)))
          else (
            let parse_timing =
              Diagnostics.start_timing t.diagnostics Diagnostics.Response_parse
            in
            let result =
              match Yojson.Safe.from_string resp_body with
              | exception exn -> parse_err (sprintf "yojson: %s" (Exn.to_string exn))
              | json ->
                (match Protocol.Infer_response.of_yojson json with
                 | Ok infer -> Ok infer
                 | Error msg -> parse_err msg)
            in
            finish_span
              t
              Diagnostics.Response_parse
              ~trace_tid
              ~trace_args:
                [ Diagnostics.Int_arg ("status", status)
                ; Diagnostics.Int_arg ("bytes", len)
                ]
              parse_timing;
            return (`Done result))))
;;

(* A request with a stale [epoch] must not publish into [conn.rw] or close the shared
   socket; it only closes a socket it dialed itself. *)
let do_request t (conn : conn) ~epoch ~trace_tid ~body ~body_len =
  let current () = conn.epoch = epoch in
  (* The [current ()] check and the [conn.rw] write must stay adjacent, with no bind
     between. *)
  let publish_or_abandon rw =
    if current ()
    then (
      conn.rw <- Some rw;
      return (`Use rw))
    else (
      let%bind () = Http1_client.close_rw rw in
      return `Abandoned)
  in
  let acquire () =
    match conn.rw with
    | Some rw -> return (`Use rw)
    | None ->
      let%bind rw = Http1_client.dial t.where in
      publish_or_abandon rw
  in
  let redial () =
    if not (current ())
    then return `Abandoned
    else (
      let%bind () = close_conn conn in
      let%bind rw = Http1_client.dial t.where in
      publish_or_abandon rw)
  in
  match%bind acquire () with
  | `Abandoned -> return (connection_reset "inference connection abandoned")
  | `Use rw ->
    (match%bind exchange t rw ~trace_tid ~body ~body_len with
     | `Done result -> return result
     | `Retry ->
       (match%bind redial () with
        | `Abandoned -> return (connection_reset "inference connection abandoned")
        | `Use rw ->
          (match%bind exchange t rw ~trace_tid ~body ~body_len with
           | `Done result -> return result
           | `Retry ->
             let%bind () = if current () then close_conn conn else return () in
             return (connection_reset "inference connection failed after redial"))))
;;

let send ?(trace_tid = 0) t ~(conn : conn) ~capability ~body ~body_len =
  let token = Inflight_capability.consume capability in
  let epoch = conn.epoch in
  let abandon kind message =
    conn.epoch <- conn.epoch + 1;
    let%bind () = close_conn conn in
    return
      { result = err ~stage:Stage.Inference_request ~kind ~message ~status:None; token }
  in
  match%bind
    Monitor.try_with ~here:[%here] (fun () ->
      Clock_ns.with_timeout
        request_timeout
        (do_request t conn ~epoch ~trace_tid ~body ~body_len))
  with
  | Ok (`Result result) -> return { result; token }
  | Ok `Timeout ->
    abandon
      Kind.Timeout
      (sprintf "inference exceeded %.0fms" (Time_ns.Span.to_ms request_timeout))
  | Error exn -> abandon Kind.Connection_reset (Exn.to_string exn)
;;

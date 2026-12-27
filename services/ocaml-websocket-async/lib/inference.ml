open! Core
open! Async

type t =
  { header_prefix : string
  ; where : Tcp.Where_to_connect.inet
  }

let create (config : Config.t) =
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
  }
;;

(* Matches the Rust gateway's 2 s request deadline. *)
let request_timeout = Time_ns.Span.of_ms 2000.

(* [epoch] fences an abandoned request (Async cannot cancel it after a timeout) from
   mutating [conn] or reusing its socket. *)
type conn = Http1_client.conn

let create_conn = Http1_client.create_conn
let close_conn = Http1_client.close_conn

module Stage = Protocol.Error_stage
module Kind = Protocol.Error_kind

type error =
  { stage : Stage.t
  ; kind : Kind.t
  ; message : string
  ; status : int option
  }

type outcome = { result : (Protocol.Infer_response.t, error) Result.t }

let err ~stage ~kind ~message ~status = Error { stage; kind; message; status }

let parse_err message =
  err ~stage:Stage.Inference_response_parse ~kind:Kind.Parse_error ~message ~status:None
;;

let connection_reset message =
  err ~stage:Stage.Inference_request ~kind:Kind.Connection_reset ~message ~status:None
;;

(* [`Retry] means the socket looked dead, so the caller may redial once. *)
let exchange t (reader, writer) ~body ~body_len =
  match%bind
    Monitor.try_with ~here:[%here] (fun () ->
      Http1_client.write_request writer ~header_prefix:t.header_prefix ~body ~body_len)
  with
  | Error _ -> return `Retry
  | Ok () ->
    (match%bind Http1_client.read_response_head reader with
     | `Closed -> return `Retry
     | `Bad_status line -> return (`Done (parse_err (sprintf "bad status line: %s" line)))
     | `Chunked_unsupported ->
       return (`Done (parse_err "chunked transfer-encoding not supported"))
     | `No_length -> return (`Done (parse_err "missing Content-Length"))
     | `Ok (status, len) ->
       (match%bind Http1_client.read_exact reader ~len with
        | None -> return `Retry
        | Some resp_body ->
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
            match Yojson.Safe.from_string resp_body with
            | exception exn ->
              return (`Done (parse_err (sprintf "yojson: %s" (Exn.to_string exn))))
            | json ->
              (match Protocol.Infer_response.of_yojson json with
               | Ok infer -> return (`Done (Ok infer))
               | Error msg -> return (`Done (parse_err msg))))))
;;

(* Reuses the session's keep-alive socket, redialing once if stale. A request with a
   stale [epoch] must not publish into [conn.rw] or close the shared socket. *)
let do_request t (conn : conn) ~epoch ~body ~body_len =
  let current () = conn.epoch = epoch in
  (* The [current ()] check and the [conn.rw] write must stay adjacent with no bind. *)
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
    (match%bind exchange t rw ~body ~body_len with
     | `Done result -> return result
     | `Retry ->
       (match%bind redial () with
        | `Abandoned -> return (connection_reset "inference connection abandoned")
        | `Use rw ->
          (match%bind exchange t rw ~body ~body_len with
           | `Done result -> return result
           | `Retry ->
             let%bind () = if current () then close_conn conn else return () in
             return (connection_reset "inference connection failed after redial"))))
;;

let send t ~(conn : conn) ~body ~body_len =
  let epoch = conn.epoch in
  let abandon kind message =
    conn.epoch <- conn.epoch + 1;
    let%bind () = close_conn conn in
    return { result = err ~stage:Stage.Inference_request ~kind ~message ~status:None }
  in
  match%bind
    Monitor.try_with ~here:[%here] (fun () ->
      Clock_ns.with_timeout request_timeout (do_request t conn ~epoch ~body ~body_len))
  with
  | Ok (`Result result) -> return { result }
  | Ok `Timeout ->
    abandon
      Kind.Timeout
      (sprintf "inference exceeded %.0fms" (Time_ns.Span.to_ms request_timeout))
  | Error exn -> abandon Kind.Connection_reset (Exn.to_string exn)
;;

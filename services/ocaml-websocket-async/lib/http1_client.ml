open! Core
open! Async

type conn =
  { mutable rw : (Reader.t * Writer.t) option
  ; mutable epoch : int
  }

let create_conn () = { rw = None; epoch = 0 }

let close_rw (reader, writer) =
  let%bind () = Writer.close writer in
  Reader.close reader
;;

let close_conn conn =
  match conn.rw with
  | None -> return ()
  | Some rw ->
    conn.rw <- None;
    close_rw rw
;;

let dial where = Tcp.connect where >>| fun (_sock, r, w) -> r, w

let write_request writer ~header_prefix ~body ~body_len =
  Writer.write writer header_prefix;
  Writer.write writer (sprintf "Content-Length: %d\r\n\r\n" body_len);
  Writer.write_bytes writer body ~pos:0 ~len:body_len;
  Writer.flushed writer
;;

let parse_status_line line =
  match String.split line ~on:' ' with
  | _ :: code :: _ -> Int.of_string_opt code
  | _ -> None
;;

(* The body must be Content-Length framed or the next request on the socket desyncs;
   chunked responses are rejected. *)
let read_response_head reader =
  match%bind Reader.read_line reader with
  | `Eof -> return `Closed
  | `Ok status_line ->
    (match parse_status_line status_line with
     | None -> return (`Bad_status status_line)
     | Some status ->
       (match%bind Http1.read_headers reader with
        | `Eof -> return `Closed
        | `Ok headers ->
          (match Http1.find headers "transfer-encoding" with
           | Some _ -> return `Chunked_unsupported
           | None ->
             (match Http1.find headers "content-length" with
              | None -> return `No_length
              | Some v ->
                (match Int.of_string_opt v with
                 | Some len -> return (`Ok (status, len))
                 | None -> return `No_length)))))
;;

let read_exact reader ~len =
  let buf = Bytes.create len in
  match%bind Reader.really_read reader ~len buf with
  | `Eof _ -> return None
  (* [buf] is not mutated after the read, so [unsafe_to_string] avoids a copy. *)
  | `Ok -> return (Some (Bytes.unsafe_to_string ~no_mutation_while_string_reachable:buf))
;;

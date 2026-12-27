type request =
  { head_len : int
  ; method_ : string
  ; path : string
  ; lines : string list
  }

type parsed =
  | Incomplete
  | Request of request

type route =
  | Respond of string
  | Upgrade of string

let trim_cr s =
  let len = String.length s in
  if len > 0 && s.[len - 1] = '\r' then String.sub s 0 (len - 1) else s
;;

let header_value lines name =
  let lower = String.lowercase_ascii name in
  List.find_map
    (fun line ->
      match String.index_opt line ':' with
      | None -> None
      | Some i ->
        let k = String.sub line 0 i |> String.trim |> String.lowercase_ascii in
        if k = lower
        then Some (String.sub line (i + 1) (String.length line - i - 1) |> String.trim)
        else None)
    lines
;;

let http_response code reason body =
  Printf.sprintf
    "HTTP/1.1 %d %s\r\n\
     Content-Length: %d\r\n\
     Content-Type: text/plain\r\n\
     Connection: close\r\n\
     \r\n\
     %s"
    code
    reason
    (String.length body)
    body
;;

let websocket_upgrade key =
  Printf.sprintf
    "HTTP/1.1 101 Switching Protocols\r\n\
     Upgrade: websocket\r\n\
     Connection: Upgrade\r\n\
     Sec-WebSocket-Accept: %s\r\n\
     \r\n"
    (Handshake.accept_key key)
;;

let parse_request b len =
  match Http_response.find_double_crlf b len with
  | None -> Incomplete
  | Some head_end ->
    let head = Bytes.sub_string b 0 head_end in
    let lines = String.split_on_char '\n' head |> List.map trim_cr in
    let request_line =
      match lines with
      | [] -> ""
      | line :: _ -> line
    in
    let parts = String.split_on_char ' ' request_line in
    let method_, path =
      match parts with
      | method_ :: path :: _ -> method_, path
      | _ -> "", ""
    in
    Request { head_len = head_end + 4; method_; path; lines }
;;

let route (r : request) =
  if r.method_ <> "GET"
  then Respond (http_response 405 "Method Not Allowed" "")
  else (
    match r.path with
    | "/health" -> Respond (http_response 200 "OK" "ok")
    | "/ws/stt" ->
      (match header_value r.lines "sec-websocket-key" with
       | None -> Respond (http_response 400 "Bad Request" "invalid websocket upgrade")
       | Some key -> Upgrade (websocket_upgrade key))
    | _ -> Respond (http_response 404 "Not Found" "not found"))
;;

type json_writer =
  { add_string : string -> unit
  ; add_char : char -> unit
  }

let json_string w s =
  w.add_char '"';
  String.iter
    (fun c ->
      match c with
      | '"' -> w.add_string "\\\""
      | '\\' -> w.add_string "\\\\"
      | '\n' -> w.add_string "\\n"
      | '\r' -> w.add_string "\\r"
      | '\t' -> w.add_string "\\t"
      | c when Char.code c < 0x20 -> w.add_string (Printf.sprintf "\\u%04x" (Char.code c))
      | c -> w.add_char c)
    s;
  w.add_char '"'
;;

let add_float w f = w.add_string (Printf.sprintf "%.17g" f)
let add_int w i = w.add_string (string_of_int i)
let add_bool w v = w.add_string (if v then "true" else "false")

let option_float b = function
  | None -> b.add_string "null"
  | Some f -> add_float b f
;;

let option_int b = function
  | None -> b.add_string "null"
  | Some i -> add_int b i
;;

let writer_of_buffer b =
  { add_string = (fun s -> Buffer.add_string b s)
  ; add_char = (fun c -> Buffer.add_char b c)
  }
;;

let starts_with_bytes b ~pos ~limit s =
  let len = String.length s in
  pos + len <= limit
  &&
  let rec loop i = i = len || (Bytes.get b (pos + i) = String.get s i && loop (i + 1)) in
  loop 0
;;

let parse_literal b ~pos ~limit s =
  if starts_with_bytes b ~pos ~limit s then Some (pos + String.length s) else None
;;

let parse_uint_bytes b ~pos ~limit =
  let rec loop i value =
    if i >= limit
    then i, value
    else (
      let code = Char.code (Bytes.get b i) in
      if code >= Char.code '0' && code <= Char.code '9'
      then loop (i + 1) ((value * 10) + code - Char.code '0')
      else i, value)
  in
  if pos >= limit
  then None
  else (
    let code = Char.code (Bytes.get b pos) in
    if code < Char.code '0' || code > Char.code '9'
    then None
    else (
      let next, value = loop pos 0 in
      Some (value, next)))
;;

let is_number_char = function
  | '0' .. '9' | '-' | '+' | '.' | 'e' | 'E' -> true
  | _ -> false
;;

let parse_float_bytes b ~pos ~limit =
  let rec loop i =
    if i < limit && is_number_char (Bytes.get b i) then loop (i + 1) else i
  in
  let next = loop pos in
  if next = pos
  then None
  else (
    match float_of_string (Bytes.sub_string b pos (next - pos)) with
    | value -> Some (value, next)
    | exception Failure _ -> None)
;;

let parse_simple_json_string b ~pos ~limit =
  if pos >= limit || Bytes.get b pos <> '"'
  then None
  else (
    let rec loop i =
      if i >= limit
      then None
      else (
        match Bytes.get b i with
        | '"' -> Some (Bytes.sub_string b (pos + 1) (i - pos - 1), i + 1)
        | '\\' -> None
        | _ -> loop (i + 1))
    in
    loop (pos + 1))
;;

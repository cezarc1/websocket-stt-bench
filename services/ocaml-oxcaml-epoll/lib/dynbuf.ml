type t =
  { mutable data : Bytes.t
  ; mutable len : int
  }

let create cap = { data = Bytes.create cap; len = 0 }

let ensure b extra =
  let need = b.len + extra in
  if need > Bytes.length b.data
  then (
    let next_len = ref (max 1 (Bytes.length b.data * 2)) in
    while !next_len < need do
      next_len := !next_len * 2
    done;
    let next = Bytes.create !next_len in
    Bytes.blit b.data 0 next 0 b.len;
    b.data <- next)
;;

let append_bytes b src pos len =
  ensure b len;
  Bytes.blit src pos b.data b.len len;
  b.len <- b.len + len
;;

let append_string b s =
  let len = String.length s in
  ensure b len;
  Bytes.blit_string s 0 b.data b.len len;
  b.len <- b.len + len
;;

let clear b = b.len <- 0

let consume_prefix b n =
  if n >= b.len
  then b.len <- 0
  else (
    Bytes.blit b.data n b.data 0 (b.len - n);
    b.len <- b.len - n)
;;

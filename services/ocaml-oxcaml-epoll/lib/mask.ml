let[@zero_alloc] copy_unmasked src ~payload_pos ~mask_pos dst ~dst_pos ~len =
  let m32 =
    Int64.logand (Int64.of_int32 (Bytes.get_int32_ne src mask_pos)) 0xFFFF_FFFFL
  in
  let m64 = Int64.logor m32 (Int64.shift_left m32 32) in
  let words = len / 8 in
  for k = 0 to words - 1 do
    let i = k * 8 in
    Bytes.set_int64_ne
      dst
      (dst_pos + i)
      (Int64.logxor (Bytes.get_int64_ne src (payload_pos + i)) m64)
  done;
  for i = words * 8 to len - 1 do
    let m = Char.code (Bytes.get src (mask_pos + (i land 3))) in
    Bytes.set
      dst
      (dst_pos + i)
      (Char.unsafe_chr (Char.code (Bytes.get src (payload_pos + i)) lxor m))
  done
;;

let[@zero_alloc] copy_unmasked_640 src ~payload_pos ~mask_pos dst ~dst_pos =
  copy_unmasked src ~payload_pos ~mask_pos dst ~dst_pos ~len:Protocol.frame_bytes
;;

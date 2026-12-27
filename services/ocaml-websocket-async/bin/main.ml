open! Core
open! Async

let main () =
  Stt_ocaml_websocket_async.Runtime.assert_stock_ocaml ();
  let config = Stt_ocaml_websocket_async.Config.from_env () in
  Stt_ocaml_websocket_async.Server.start config
;;

let () =
  don't_wait_for (main ());
  never_returns (Scheduler.go ())
;;

# Two rules for a session

What the proofs in `core` and `protocol` say, in plain words, for a reader who won't read them. The plain words came first. Two independent reviews then looked for broken servers that satisfy them, and found several. The rules below refuse those, or say that they don't.

A session is the state of one connection. It does no IO: `connection.rt` calls `receive` with bytes that came, `wrote` after bytes went out, `elapse` when time passed, `reply` when a request is over, and `fail` when one was lost.

## Rule 1: one request at a time

> When `elapse` gives out a request, no later call gives out another until `reply` is called.

It holds for every sequence of calls (`OneAtATime` in [specs/Sessions.antt](specs/Sessions.antt)). `reply` always ends the request, in every stage of the session.

The compiler adds to this. `reply` takes a `Finished`, which only `Request::over` makes, and that uses the request up. No request can be copied. So a program that replies twice to one request doesn't compile.

## Rule 2: exactly the frames it names

> Number the frames that a session keeps 1, 2, 3 and so on, and lay their audio end to end. A request that names frames `a` to `b` has the bytes from `640 (a - 1)` up to but not including `640 b`. `a` is one more than the last frame that was sent, or 1 at first, and `a ≤ b`. `b` is the last frame that was kept before the request began.

So no kept frame is missing, repeated, out of order, cut or changed. This too holds for every sequence of calls (`ExactlyItsFrames`).

A server that keeps nothing or sends nothing would satisfy that much. So the contracts in [src/session.rt](src/session.rt) promise more of each function:

- **A frame is kept** (`read_frame`). While the session streams, isn't inside a split message and has fewer than 1,000 frames waiting, a whole WebSocket frame at the front of its input, with 640 bytes of audio, is kept. The audio is what the client masked. The session goes on streaming, and is as ready for the next frame. At most 1,000 frames wait.
- **Requests go out** (`elapse`). When the flush is due, a request begins unless one is open or no audio waits. Before that, the call changes nothing at all.
- **The flush becomes due.** It is an interval and the phase after the `start`, and only `elapse` moves it after that: to the first point of the same grid that is later than now. So flushes that were missed don't come in a burst. `deadline` never asks to be woken later than that.
- **Closing ends it.** A session that closes stays closed, and gives out no request. `wrote` and `reply` never move one to that stage.
- **The reply's numbers.** The session keeps the frame numbers and the byte count of the request that it gave out, and nothing changes them before `reply`.

The rules are stated with the same definition, `Does`, that the contracts of the real functions use.

## Broken versions

`tests/mutants.sh` breaks the code in 45 ways, and expects a proof or the compiler to refuse each. Among them are the servers that the reviews came up with, unless the next section lists them.

## What isn't proved

**Of a session:**

- **From the socket to `read_frame`.** That `receive` goes through all of its input, once and in order. One that skips a frame satisfies both rules, since the frame was never kept, and so does one that keeps a frame that nobody sent. The same goes for input that waits while 1,000 frames do. Tests cover this.
- **That a session streams at all.** That a valid upgrade and a valid `start` are accepted, and that it closes only for a good reason. A message in fragments has no promise either.
- **When it gives up on its peer.** That a session expires only after its peer has taken no bytes for 5 s, or hasn't closed in time, and that `deadline` isn't needlessly early.
- **The replies.** That there is one for each request, what the JSON says, and that it shows the kept numbers.
- **That calls return.** `core` can't panic or loop, but `protocol` may. The rules speak of calls that returned.

**Of what is around it:**

- **A reply too early.** `Request::over` can be called while the server still works. That `connection.rt` calls it only after `infer` has returned is plain from its two lines, and not proved. Nor can the compiler tell a request of this session from one of another, or of a `Flight` made on the side. `connection.rt` has one session and one set of requests.
- **What "over" means to the inference server.** After a timeout, a lost connection or an overlong response, the task drops its exchange. That rattle-h2 then cancels it, and that the server stops, isn't proved. If it doesn't, the server can still work on the old request when the next one comes.
- **`connection.rt` drives the session.** That it passes on all bytes in order, waits for `deadline`, and starts one `infer` with the request that it got. If the task of a request panics, it calls `fail`, and the connection closes with 1011. Audio that waited is lost.
- **`upstream.rt` sends the bytes that it was given,** once. It passes them to rattle-h2 in one call, and doesn't try again. What rattle-h2 proves of its frames isn't tied to our rule.
- Everything in `BENCHMARK.md` under "What is trusted".

# Two rules for a session, before they are proved

Written before the specs and the proofs, so that a reader can judge what is claimed without reading either. **Nothing here is proved yet** beyond what `core` proves today.

## Rule 1: one request at a time

> From the moment a session hands out audio for a request until that request is over, it hands out no other.

**Over** means that the task that sent the request has ended: with an answer, an error, or the 2,000 ms timeout.

Where it has to hold:

1. *In the session.* After `elapse` gives out a request, it gives out none until `reply` is called. `receive`, `wrote` and every other public function never give one out, and never mark the pending one as over.
2. *Between the session and the task.* `reply` can only be called with the ticket that came with that request. The ticket can't be copied or made by anybody else. The task that sends the request holds it, and gives it back when it ends. So a program that replies early doesn't compile.

## Rule 2: exactly the frames it names

> Number the frames that a session accepts 1, 2, 3 and so on, as they come. A request that names frames `a` to `b` carries bytes `640 (a - 1)` to `640 b` of all accepted audio, laid end to end. The first request begins at frame 1, and each later one at the frame after the last that was sent.

So no frame is missing, repeated, out of order, cut or changed, and the numbers are the right ones. It holds for the audio that `elapse` returns, and for the numbers that the session keeps for its reply.

*A frame is accepted* when `read_message` gets a binary message of 640 bytes while streaming, and there is room. A rule that said only this much would hold for a session that accepts nothing, so there is a third part:

> While fewer than 1,000 frames wait, a 640-byte frame that the session is given is accepted. When a flush is due, audio waits and no request is open, a request is given out.

## Versions that have to be refused

| Broken version | Rule |
|---|---|
| Refuses every frame | 2, third part |
| Never sends | 2, third part |
| Opens a second request while one is open | 1 |
| `receive` marks the open request as over | 1 |
| Replies without the ticket, or uses it twice | 1, by the compiler |
| Drops a frame's bytes but counts it | 2 |
| Adds a frame's bytes twice | 2 |
| Puts a new frame before the older ones | 2 |
| Keeps the audio after it was sent | 2 |
| Names a range that begins or ends one off | 2 |
| Keeps other numbers for the reply than it sent | 2 |

## What stays assumed

- **rattle-async runs a task to its end,** and gives back what that task returned. A ticket of another connection isn't told apart: each connection has its own task set, which is plain from `connection.rt`'s one loop.
- **What "over" means to the inference server.** After a timeout, the task drops its request. That rattle-h2 then cancels it, and that the server stops, isn't proved. If it doesn't, the server can still be working on the old request when the next one comes.
- **`upstream.rt` sends the bytes that it was given.** It passes them to rattle-h2 in one call. What rattle-h2 proves of its frames isn't tied to our rule.
- **WebSocket decoding.** That the 640 bytes are what the client sent rests on `wire-core`.
- **The text of the reply.** That the JSON shows the kept numbers is tested.
- Everything in `BENCHMARK.md` under "What is trusted".

Neither rule says when a request goes out, or that the session goes on at all. The 1,000 ms grid stays tested.

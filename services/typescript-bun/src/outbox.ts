import { CLOSE_INTERNAL_ERROR, REASON_SEND_DROPPED } from "./protocol.ts";
import type { SocketLike } from "./session.ts";

export class BoundedOutbox {
  private readonly socket: SocketLike;
  private readonly depth: number;
  private readonly queue: string[] = [];
  private readonly waiters: Array<() => void> = [];
  private closed = false;
  private pendingBackpressure = 0;

  public constructor(socket: SocketLike, depth: number) {
    this.socket = socket;
    this.depth = depth;
  }

  public async enqueue(message: string): Promise<void> {
    while (!this.closed && this.occupiedSlots() >= this.depth) {
      // biome-ignore lint/performance/noAwaitInLoops: back-pressure waiter loop
      await new Promise<void>((resolve) => this.waiters.push(resolve)); // oxlint-disable-line no-await-in-loop
    }
    if (this.closed) {
      return;
    }
    this.queue.push(message);
    this.drain();
  }

  public drain(): void {
    if (this.closed) {
      return;
    }
    if (this.pendingBackpressure > 0) {
      if ((this.socket.getBufferedAmount?.() ?? 0) > 0) {
        return;
      }
      // The send loop returns on the first -1, so pendingBackpressure is 0 or 1 here.
      this.pendingBackpressure = 0;
      this.resolveSpace();
    }
    while (this.queue.length > 0) {
      const next = this.queue[0];
      if (next === undefined) {
        return;
      }
      const status = this.socket.send(next);
      if (status === 0) {
        // Bun dropped the message; close instead of leaving a silent seq gap.
        this.close();
        this.socket.close(CLOSE_INTERNAL_ERROR, REASON_SEND_DROPPED);
        return;
      }
      this.queue.shift();
      if (status < 0) {
        this.pendingBackpressure = 1;
        this.resolveSpace();
        return;
      }
      this.resolveSpace();
    }
  }

  public close(): void {
    this.closed = true;
    this.queue.length = 0;
    this.pendingBackpressure = 0;
    while (this.waiters.length > 0) {
      this.waiters.shift()?.();
    }
  }

  private occupiedSlots(): number {
    return this.queue.length + this.pendingBackpressure;
  }

  private resolveSpace(): void {
    this.waiters.shift()?.();
  }
}

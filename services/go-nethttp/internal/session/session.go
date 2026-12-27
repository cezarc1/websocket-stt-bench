package session

import (
	"context"
	"errors"
	"io"
	"math/rand/v2"
	"sync"
	"time"

	"github.com/cezarc1/websocket-stt-bench/services/go-nethttp/internal/protocol"
	"github.com/coder/websocket"
)

const (
	CloseProtocolError   uint16 = 1002
	CloseUnsupportedData uint16 = 1003
	ReasonNeedStart             = "first message must be start"
	ReasonTextAfterStart        = "expected binary PCM frames after start"
	ReasonBadFrameSize          = "expected 640 byte PCM frame"
	typicalBatch                = 50
	// Timer jitter makes some batches 51 or 52 frames; room for those without regrowing.
	batchCapFrames = 64
	// Oversized messages must be classified here (1003 / 1002), not hit the library limit (1009).
	MaxMessageBytes = 8 * 1024
)

type MessageType int

const (
	MessageText MessageType = iota + 1
	MessageBinary
)

type Config struct {
	CPUPasses    uint32
	ModelDelayMS uint64
}

type Runner interface {
	Infer(ctx context.Context, body []byte, cpuPasses uint32) (protocol.Prediction, error)
}

// batch is the audio received since the last flush: the frames back to back,
// already in the shape of the inference request body.
type batch struct {
	pcm      []byte
	firstSeq uint64
	frames   int
	oldestAt time.Time
	newestAt time.Time
}

func newBatch() batch {
	return batch{pcm: make([]byte, 0, batchCapFrames*protocol.FrameBytes)}
}

func (b *batch) newestSeq() uint64 {
	return b.firstSeq + uint64(b.frames) - 1
}

type Core struct {
	config      Config
	runner      Runner
	outboxDepth int
	inflight    chan struct{}
	// One byte longer than a frame, so an oversized message is seen without reading it all.
	scratch [protocol.FrameBytes + 1]byte

	mu      sync.Mutex
	started bool
	seq     uint64
	pending batch
}

func NewCore(config Config, runner Runner, outboxDepth int) *Core {
	if outboxDepth < 1 {
		outboxDepth = 1
	}
	inflight := make(chan struct{}, 1)
	inflight <- struct{}{}
	return &Core{
		config:      config,
		runner:      runner,
		outboxDepth: outboxDepth,
		inflight:    inflight,
		pending:     newBatch(),
	}
}

func (c *Core) bufferedFrames() int {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.pending.frames
}

func (c *Core) Run(ctx context.Context, conn *websocket.Conn, flushInterval, flushPhaseJitter time.Duration) {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	defer func() {
		_ = conn.CloseNow()
	}()

	// The library registers a callback on the read context for every frame, which on a
	// cancellable context locks its parent each time. Reads get one that cannot be
	// cancelled; cancellation closes the socket instead, which ends the read.
	stop := context.AfterFunc(ctx, func() { _ = conn.CloseNow() })
	defer stop()
	readCtx := context.Background()

	if !c.readStart(readCtx, conn) {
		return
	}

	outbox := make(chan string, c.outboxDepth)
	go c.writeLoop(ctx, cancel, conn, outbox)
	go c.flushLoop(ctx, outbox, flushInterval, flushPhaseJitter)

	for {
		messageType, payload, err := c.readFrame(readCtx, conn)
		if err != nil {
			if status := websocket.CloseStatus(err); status == websocket.StatusNormalClosure || status == websocket.StatusGoingAway {
				_ = conn.Close(websocket.StatusNormalClosure, "")
			}
			return
		}

		code, reason, shouldClose := c.handleMessage(fromWebsocketType(messageType), payload, time.Now())
		if shouldClose {
			_ = conn.Close(websocket.StatusCode(code), reason)
			return
		}
	}
}

// readFrame reads the next message into the connection's scratch buffer, which the next
// call overwrites. A message longer than a frame comes back one byte too long and unread
// past that, so it is classified here (1003 / 1002) and never reaches the library's limit.
func (c *Core) readFrame(ctx context.Context, conn *websocket.Conn) (websocket.MessageType, []byte, error) {
	messageType, reader, err := conn.Reader(ctx)
	if err != nil {
		return 0, nil, err
	}
	n, err := io.ReadFull(reader, c.scratch[:])
	// The bare sentinels mean the message ended before the scratch filled. A connection
	// that dies mid-frame arrives wrapped by the library and must stay an error.
	if err == io.EOF || err == io.ErrUnexpectedEOF { //nolint:errorlint // see above
		err = nil
	}
	return messageType, c.scratch[:n], err
}

// readStart caps the payload at MaxMessageBytes+1 so the library's read limit (n+1) never fires.
func (c *Core) readStart(ctx context.Context, conn *websocket.Conn) bool {
	messageType, reader, err := conn.Reader(ctx)
	if err != nil {
		return false
	}
	payload, err := io.ReadAll(io.LimitReader(reader, MaxMessageBytes+1))
	if err != nil {
		return false
	}
	code, reason, shouldClose := c.handleMessage(fromWebsocketType(messageType), payload, time.Now())
	if shouldClose {
		_ = conn.Close(websocket.StatusCode(code), reason)
		return false
	}
	return true
}

func (c *Core) handleMessage(messageType MessageType, payload []byte, receivedAt time.Time) (uint16, string, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()

	if !c.started {
		if messageType != MessageText || protocol.ParseStartMessage(payload) != nil {
			return CloseProtocolError, ReasonNeedStart, true
		}
		c.started = true
		return 0, "", false
	}

	if messageType == MessageText {
		return CloseProtocolError, ReasonTextAfterStart, true
	}
	if messageType != MessageBinary || !protocol.IsPCMFrame(payload) {
		return CloseUnsupportedData, ReasonBadFrameSize, true
	}

	c.seq++
	if c.pending.frames == 0 {
		c.pending.firstSeq = c.seq
		c.pending.oldestAt = receivedAt
	}
	c.pending.pcm = append(c.pending.pcm, payload...)
	c.pending.frames++
	c.pending.newestAt = receivedAt
	return 0, "", false
}

func (c *Core) flushLoop(ctx context.Context, outbox chan<- string, flushInterval, flushPhaseJitter time.Duration) {
	if flushInterval <= 0 {
		flushInterval = time.Second
	}

	jitter := time.Duration(rand.Float64() * float64(flushPhaseJitter))
	expected := time.Now().Add(flushInterval + jitter)
	timer := time.NewTimer(time.Until(expected))
	defer timer.Stop()

	for {
		select {
		case <-ctx.Done():
			return
		case <-timer.C:
			now := time.Now()
			flushLatenessMS := durationMS(now, expected)
			c.flushToOutbox(ctx, outbox, flushLatenessMS)

			expected = expected.Add(flushInterval)
			timer.Reset(maxDuration(0, time.Until(expected)))
		}
	}
}

func (c *Core) flushToOutbox(ctx context.Context, outbox chan<- string, flushLatenessMS float64) {
	if !c.tryAcquireInflight() {
		return
	}

	batch := c.drainBuffer()
	if batch.frames == 0 {
		c.releaseInflight()
		return
	}

	go func() {
		defer c.releaseInflight()

		payload, ok := c.processBatch(ctx, &batch, flushLatenessMS)
		if !ok {
			return
		}
		select {
		case outbox <- string(payload):
		case <-ctx.Done():
		}
	}()
}

func (c *Core) writeLoop(ctx context.Context, cancel context.CancelFunc, conn *websocket.Conn, outbox <-chan string) {
	for {
		select {
		case <-ctx.Done():
			return
		case payload := <-outbox:
			writeCtx, writeCancel := context.WithTimeout(ctx, 2*time.Second)
			err := conn.Write(writeCtx, websocket.MessageText, []byte(payload))
			writeCancel()
			if err != nil {
				cancel()
				return
			}
		}
	}
}

func (c *Core) processBatch(ctx context.Context, batch *batch, flushLatenessMS float64) ([]byte, bool) {
	startedAt := time.Now()

	prediction, err := c.runner.Infer(ctx, batch.pcm, c.config.CPUPasses)
	if err != nil {
		if errors.Is(ctx.Err(), context.Canceled) || errors.Is(ctx.Err(), context.DeadlineExceeded) {
			return nil, false
		}
		payload, marshalErr := marshalInferenceError(err, batch, startedAt, flushLatenessMS, c.bufferedFrames())
		return payload, marshalErr == nil
	}

	partial := protocol.NewPartialMessage(
		prediction,
		batch.firstSeq,
		batch.newestSeq(),
		batch.frames,
		c.config.CPUPasses,
		c.config.ModelDelayMS,
		flushLatenessMS,
	)
	payload, err := protocol.MarshalPartialMessage(&partial)
	return payload, err == nil
}

func (c *Core) tryAcquireInflight() bool {
	select {
	case <-c.inflight:
		return true
	default:
		return false
	}
}

func (c *Core) releaseInflight() {
	select {
	case c.inflight <- struct{}{}:
	default:
	}
}

// drainBuffer hands over the pending batch and starts a new one. The request body is the
// batch's own buffer, so it gets a fresh one rather than being reused.
func (c *Core) drainBuffer() batch {
	c.mu.Lock()
	defer c.mu.Unlock()

	if c.pending.frames == 0 {
		return batch{}
	}
	drained := c.pending
	c.pending = newBatch()
	return drained
}

func fromWebsocketType(messageType websocket.MessageType) MessageType {
	if messageType == websocket.MessageText {
		return MessageText
	}
	if messageType == websocket.MessageBinary {
		return MessageBinary
	}
	return 0
}

func durationMS(now, earlier time.Time) float64 {
	if now.Before(earlier) {
		return 0
	}
	return now.Sub(earlier).Seconds() * 1000
}

func maxDuration(a, b time.Duration) time.Duration {
	if a > b {
		return a
	}
	return b
}

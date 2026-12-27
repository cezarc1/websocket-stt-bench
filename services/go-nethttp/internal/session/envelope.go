package session

import (
	"time"

	"github.com/cezarc1/websocket-stt-bench/services/go-nethttp/internal/inference"
	"github.com/cezarc1/websocket-stt-bench/services/go-nethttp/internal/protocol"
)

func marshalInferenceError(
	err error,
	batch *batch,
	startedAt time.Time,
	flushLatenessMS float64,
	bufferFrames int,
) ([]byte, error) {
	details := inference.AsDetails(err)
	elapsedMS := durationMS(time.Now(), startedAt)
	return protocol.MarshalErrorMessage(&protocol.ErrorMessage{
		Type:                   protocol.ErrorType,
		Stage:                  details.Stage,
		Kind:                   details.Kind,
		Message:                details.Message,
		OldestFrameSeq:         batch.firstSeq,
		NewestFrameSeq:         batch.newestSeq(),
		Frames:                 batch.frames,
		AudioBytes:             uint64(len(batch.pcm)),
		OldestAgeMS:            durationMS(time.Now(), batch.oldestAt),
		NewestAgeMS:            durationMS(time.Now(), batch.newestAt),
		FlushLatenessMS:        flushLatenessMS,
		InferenceElapsedMS:     &elapsedMS,
		InflightGatewayBatches: 1,
		GatewayBufferFrames:    bufferFrames,
		InferenceStatus:        details.Status,
		Retryable:              details.Retryable,
	})
}

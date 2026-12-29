// Upload progress and delivery results for attachments and stickers.
package main

import (
	"context"
	"errors"
	"net/http"
	"strconv"
	"time"

	"go.mau.fi/mautrix-meta/pkg/messagix/httpclient"
	"go.mau.fi/mautrix-meta/pkg/messagix/socket"
)

// uploadTimeout covers the upload itself and the send that follows it.
const uploadTimeout = 10 * time.Minute

// uploadContext reports the upload of clientTag as "sendProgress" events, one per 2%.
func uploadContext(thread, clientTag string) (context.Context, context.CancelFunc) {
	ctx, cancel := context.WithTimeout(context.Background(), uploadTimeout)
	if clientTag == "" {
		return ctx, cancel
	}
	last := -1
	return httpclient.WithUploadProgress(ctx, func(sent, total int64) {
		if step := int(sent * 50 / total); step != last {
			last = step
			emit(map[string]any{"type": "sendProgress", "thread": thread, "clientTag": clientTag, "progress": float64(sent) / float64(total)})
		}
	}), cancel
}

// progressTransport adds upload progress to the E2EE media client.
type progressTransport struct{ base http.RoundTripper }

func (t progressTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	req = req.Clone(req.Context())
	httpclient.TrackUpload(req)
	return t.base.RoundTrip(req)
}

func newProgressHTTPClient() *http.Client {
	return &http.Client{Transport: progressTransport{http.DefaultTransport.(*http.Transport).Clone()}}
}

func sendFailed(thread, clientTag, msg string) {
	emit(map[string]any{"type": "sendFailed", "thread": thread, "clientTag": clientTag, "msg": msg})
}

// runSend runs a send task and reports its outcome for clientTag: "sent" once the server
// message ID is known, an error if it is rejected. It returns only the rejection; a task
// accepted without an ID yet is confirmed by the socket row, or reported as unconfirmed.
func runSend(ctx context.Context, thread, clientTag string, task *socket.SendMessageTask) error {
	ctx, cancel := context.WithTimeout(ctx, 45*time.Second)
	defer cancel()
	otid := strconv.FormatInt(task.Otid, 10)
	if clientTag != "" {
		outgoingTexts.Store(otid, outgoingText{thread, clientTag})
	}
	tbl, err := runTasks(ctx, task)
	if err == nil && tbl == nil {
		err = errors.New("missing send task response")
	}
	if err == nil {
		for _, f := range tbl.LSMarkOptimisticMessageFailed {
			if f.OTID == "" || f.OTID == otid {
				err = errors.New(firstNonEmpty(f.Message, "server rejected message"))
				break
			}
		}
	}
	if err == nil {
		for _, f := range tbl.LSHandleFailedTask {
			if f.OTID == "" || f.OTID == otid {
				err = errors.New(firstNonEmpty(f.Message, "task failed on server"))
				break
			}
		}
	}
	if err != nil {
		outgoingTexts.Delete(otid)
		return err
	}
	if _, waiting := outgoingTexts.Load(otid); waiting {
		time.AfterFunc(2*time.Minute, func() {
			if _, waiting := outgoingTexts.LoadAndDelete(otid); waiting {
				sendFailed(thread, clientTag, "Delivery unconfirmed. Check the conversation before resending.")
			}
		})
	}
	return nil
}

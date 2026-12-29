package httpclient

import (
	"context"
	"io"
	"net/http"
)

type uploadProgressKey struct{}

// WithUploadProgress makes requests sent with the returned context report how much of their
// body has been handed to the connection.
func WithUploadProgress(ctx context.Context, fn func(sent, total int64)) context.Context {
	return context.WithValue(ctx, uploadProgressKey{}, fn)
}

type progressBody struct {
	io.ReadCloser
	sent, total int64
	fn          func(sent, total int64)
}

func (p *progressBody) Read(b []byte) (int, error) {
	n, err := p.ReadCloser.Read(b)
	if n > 0 {
		p.sent += int64(n)
		p.fn(p.sent, p.total)
	}
	return n, err
}

// TrackUpload wraps the request body when the request's context asks for progress.
func TrackUpload(req *http.Request) {
	fn, ok := req.Context().Value(uploadProgressKey{}).(func(sent, total int64))
	if ok && req.Body != nil && req.ContentLength > 0 {
		req.Body = &progressBody{ReadCloser: req.Body, total: req.ContentLength, fn: fn}
	}
}

package main

import (
	"context"
	"testing"
)

func TestMuteTask(t *testing.T) {
	threadTypes[45678] = 18 // Community group
	defer delete(threadTypes, 45678)
	hybridJIDToFB[34567] = 56789
	defer delete(hybridJIDToFB, 34567)
	for _, tc := range []struct {
		id                 string
		mute               bool
		key, group, expiry int64
	}{
		{"45678", true, 45678, 104, -1},
		{"45678", false, 45678, 104, 0},
		{"123", true, 123, 1, -1},
		{"123", false, 123, 1, 0},
		{"e:34567", true, 56789, 95, -1},
		{"e:34567", false, 56789, 95, 0},
	} {
		task, err := muteTask(tc.id, tc.mute)
		if err != nil || task.ThreadKey != tc.key || task.SyncGroup != tc.group || task.MuteExpireTimeMS != tc.expiry {
			t.Fatalf("%+v: got %+v, %v", tc, task, err)
		}
	}
	if _, err := muteTask("e:bad", true); err == nil {
		t.Fatal("invalid thread accepted")
	}
	if err := sendMute(context.Background(), "123", true); err == nil {
		t.Fatal("disconnected mute succeeded")
	}
}

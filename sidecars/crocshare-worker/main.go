package main

import (
	"bufio"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/schollz/croc/v11/src/croc"
	"github.com/schollz/croc/v11/src/logger"
	"github.com/schollz/croc/v11/src/models"
	"github.com/schollz/croc/v11/src/pakekey"
)

type Event struct {
	Event     string  `json:"event"`
	Role      string  `json:"role,omitempty"`
	TxID      string  `json:"tx_id,omitempty"`
	File      string  `json:"file,omitempty"`
	FinalPath string  `json:"final_path,omitempty"`
	Bytes     int64   `json:"bytes,omitempty"`
	Total     int64   `json:"total,omitempty"`
	BPS       int64   `json:"bps,omitempty"`
	Percent   float64 `json:"percent,omitempty"`
	SHA256    string  `json:"sha256,omitempty"`
	FreeBytes uint64  `json:"free_bytes,omitempty"`
	NeedBytes uint64  `json:"need_bytes,omitempty"`
	OK        *bool   `json:"ok,omitempty"`
	Code      string  `json:"code,omitempty"`
	Error     string  `json:"error,omitempty"`
}

type emitter struct {
	mu sync.Mutex
	w  *os.File
}

func (e *emitter) emit(ev Event) {
	e.mu.Lock()
	defer e.mu.Unlock()
	b, _ := json.Marshal(ev)
	_, _ = e.w.Write(append(b, '\n'))
}

func fileSHA256(path string) (string, int64, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", 0, err
	}
	defer f.Close()
	h := sha256.New()
	n, err := io.Copy(h, f)
	if err != nil {
		return "", 0, err
	}
	return hex.EncodeToString(h.Sum(nil)), n, nil
}

// directoryStats walks a folder without following symlinks or junctions and
// returns the total regular-file bytes, file count and folder count.
func directoryStats(root string) (int64, int, int, error) {
	var total int64
	var files, dirs int
	err := filepath.Walk(root, func(path string, info os.FileInfo, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		if info.Mode()&os.ModeSymlink != 0 {
			return fmt.Errorf("symbolic links aren't transferred: %s", path)
		}
		if info.IsDir() {
			dirs++
			return nil
		}
		if !info.Mode().IsRegular() {
			return fmt.Errorf("unsupported folder entry: %s", path)
		}
		files++
		total += info.Size()
		return nil
	})
	return total, files, dirs, err
}

func uniqueDestPath(dir, name string) (string, error) {
	base := filepath.Base(name)
	if base == "" || base == "." || base == ".." || base == string(filepath.Separator) {
		return "", fmt.Errorf("invalid filename %q", name)
	}
	cand := filepath.Join(dir, base)
	if _, err := os.Stat(cand); errors.Is(err, os.ErrNotExist) {
		return cand, nil
	} else if err != nil {
		return "", err
	}
	ext := filepath.Ext(base)
	stem := strings.TrimSuffix(base, ext)
	for i := 1; i < 10000; i++ {
		cand = filepath.Join(dir, fmt.Sprintf("%s (%d)%s", stem, i, ext))
		if _, err := os.Stat(cand); errors.Is(err, os.ErrNotExist) {
			return cand, nil
		} else if err != nil {
			return "", err
		}
	}
	return "", fmt.Errorf("no free destination name for %q", base)
}

func safetyMargin(need uint64) uint64 {
	m := need / 10
	const minM = 16 << 20
	const maxM = 64 << 20
	if m < minM {
		m = minM
	}
	if m > maxM {
		m = maxM
	}
	return m
}

func startCancelListener(cancel context.CancelFunc) {
	sig := make(chan os.Signal, 2)
	signal.Notify(sig, os.Interrupt, syscall.SIGTERM)
	go func() {
		<-sig
		cancel()
	}()
	go func() {
		sc := bufio.NewScanner(os.Stdin)
		for sc.Scan() {
			if strings.TrimSpace(strings.ToLower(sc.Text())) == "cancel" {
				cancel()
				return
			}
		}
		// The parent owns our stdin pipe. EOF means RustCord exited or is
		// restarting for an update; do not leave this worker running alone.
		cancel()
	}()
}

func monitorProgress(ctx context.Context, stop <-chan struct{}, em *emitter, role, txID string, c *croc.Client, fallbackTotal int64, fallbackFile string) {
	t := time.NewTicker(150 * time.Millisecond)
	defer t.Stop()
	start := time.Now()
	var lastBytes int64 = -1
	var lastTime = start
	var bps int64
	for {
		select {
		case <-stop:
			return
		case <-ctx.Done():
			return
		case <-t.C:
			b := c.TotalSent
			total := fallbackTotal
			name := fallbackFile
			if len(c.FilesToTransfer) > 0 {
				idx := c.FilesToTransferCurrentNum
				if idx >= 0 && idx < len(c.FilesToTransfer) {
					if c.FilesToTransfer[idx].Size > 0 {
						total = c.FilesToTransfer[idx].Size
					}
					if c.FilesToTransfer[idx].Name != "" {
						name = c.FilesToTransfer[idx].Name
					}
				}
			}
			now := time.Now()
			if b != lastBytes {
				if lastBytes >= 0 && b > lastBytes {
					dt := now.Sub(lastTime).Seconds()
					if dt > 0 {
						bps = int64(float64(b-lastBytes) / dt)
					}
				}
				lastBytes = b
				lastTime = now
				var pct float64
				if total > 0 {
					pct = float64(b) * 100.0 / float64(total)
					if pct > 100 {
						pct = 100
					}
				}
				em.emit(Event{
					Event:   "progress",
					Role:    role,
					TxID:    txID,
					File:    name,
					Bytes:   b,
					Total:   total,
					BPS:     bps,
					Percent: pct,
				})
			}
		}
	}
}

func cmdPreflight(em *emitter, args []string) int {
	fs := flag.NewFlagSet("preflight", flag.ContinueOnError)
	dir := fs.String("dir", "", "target directory")
	need := fs.Uint64("need", 0, "required bytes")
	if err := fs.Parse(args); err != nil {
		em.emit(Event{Event: "error", Code: "bad_args", Error: err.Error()})
		return 2
	}
	if *dir == "" {
		em.emit(Event{Event: "error", Code: "bad_args", Error: "--dir required"})
		return 2
	}
	if err := os.MkdirAll(*dir, 0o700); err != nil {
		em.emit(Event{Event: "error", Code: "dir_error", Error: err.Error()})
		return 1
	}
	free, err := freeDiskBytes(*dir)
	if err != nil {
		em.emit(Event{Event: "error", Code: "disk_query", Error: err.Error()})
		return 1
	}
	req := *need + safetyMargin(*need)
	ok := free >= req
	ev := Event{Event: "preflight", OK: &ok, FreeBytes: free, NeedBytes: req}
	if !ok {
		ev.Code = "low_disk"
		ev.Error = fmt.Sprintf("need %d bytes (incl. safety margin), have %d bytes free", req, free)
	}
	em.emit(ev)
	if !ok {
		return 3
	}
	return 0
}

func cmdSend(em *emitter, args []string) int {
	fs := flag.NewFlagSet("send", flag.ContinueOnError)
	file := fs.String("file", "", "source file path")
	txID := fs.String("tx", "", "transfer id")
	secret := fs.String("secret", "", "croc shared secret")
	relay := fs.String("relay", "", "optional relay address (empty = croc default public relay)")
	relayPass := fs.String("relay-password", models.DEFAULT_PASSPHRASE, "relay password (defaults to croc's public relay passphrase)")
	noLocal := fs.Bool("no-local", true, "disable local LAN discovery")
	throttle := fs.String("throttle", "", "optional upload throttle (for tests)")
	expectedSHA := fs.String("expected-sha256", "", "optional expected source SHA-256")
	computeSHA := fs.Bool("compute-sha256", true, "compute source SHA-256 before sending")
	if err := fs.Parse(args); err != nil {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "bad_args", Error: err.Error()})
		return 2
	}
	if *file == "" || *secret == "" {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "bad_args", Error: "--file and --secret required"})
		return 2
	}
	fi, err := os.Lstat(*file)
	if err != nil {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "missing_source", Error: err.Error()})
		return 1
	}
	isDir := fi.IsDir()
	if !isDir && !fi.Mode().IsRegular() {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "invalid_source", Error: "source must be a regular file or folder"})
		return 1
	}
	origSize := fi.Size()
	origMod := fi.ModTime()
	if isDir {
		var files int
		origSize, files, _, err = directoryStats(*file)
		if err != nil {
			em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "invalid_source", Error: err.Error()})
			return 1
		}
		if files == 0 {
			// An empty folder is still a valid transfer.
			origSize = 0
		}
	}
	em.emit(Event{Event: "preparing", Role: "send", TxID: *txID, File: filepath.Base(*file), Total: origSize})
	var sum string
	if !isDir && (*computeSHA || *expectedSHA != "") {
		sum, _, err = fileSHA256(*file)
		if err != nil {
			em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "hash_error", Error: err.Error()})
			return 1
		}
		if *expectedSHA != "" && !strings.EqualFold(sum, strings.TrimSpace(*expectedSHA)) {
			em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "source_changed", Error: "source SHA-256 no longer matches"})
			return 4
		}
	}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	startCancelListener(cancel)

	absFile, err := filepath.Abs(*file)
	if err != nil {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "path_error", Error: err.Error()})
		return 1
	}
	filesInfo, emptyFolders, totalFolders, err := croc.GetFilesInfo([]string{absFile}, false, false, nil)
	if err != nil {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "file_info", Error: err.Error()})
		return 1
	}
	relayAddr := *relay
	if relayAddr == "" {
		relayAddr = models.DEFAULT_RELAY
	}
	opts := croc.Options{
		IsSender:         true,
		SharedSecret:     *secret,
		RelayAddress:     relayAddr,
		RelayPassword:    *relayPass,
		PublicRelay:      *relay == "",
		DisableLocal:     *noLocal,
		NoPrompt:         true,
		NoUpdateCheck:    true,
		DisableClipboard: true,
		IgnoreStdin:      true,
		Quiet:            true,
		ThrottleUpload:   *throttle,
		Curve:            pakekey.DefaultCurve,
		Transport:        croc.TransportRelay,
	}
	c, err := croc.NewCtx(ctx, opts)
	if err != nil {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "croc_init", Error: err.Error()})
		return 1
	}
	em.emit(Event{Event: "started", Role: "send", TxID: *txID, File: filepath.Base(absFile), Total: origSize, SHA256: sum})
	stopMon := make(chan struct{})
	go monitorProgress(ctx, stopMon, em, "send", *txID, c, origSize, filepath.Base(absFile))
	sendErr := c.Send(filesInfo, emptyFolders, totalFolders)
	close(stopMon)

	if ctx.Err() != nil {
		em.emit(Event{Event: "cancelled", Role: "send", TxID: *txID})
		return 130
	}
	if sendErr != nil {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "transfer_failed", Error: sendErr.Error()})
		return 1
	}
	// Post-send changed-source check
	changed := false
	if isDir {
		nowSize, _, _, statErr := directoryStats(absFile)
		changed = statErr != nil || nowSize != origSize
	} else if fi2, statErr := os.Lstat(absFile); statErr != nil || fi2.Size() != origSize || !fi2.ModTime().Equal(origMod) {
		changed = true
	}
	if changed {
		em.emit(Event{Event: "error", Role: "send", TxID: *txID, Code: "source_changed", Error: "source file changed during transfer"})
		return 4
	}
	em.emit(Event{Event: "completed", Role: "send", TxID: *txID, File: filepath.Base(absFile), Bytes: origSize, Total: origSize, Percent: 100, SHA256: sum})
	return 0
}

func cmdReceive(em *emitter, args []string) int {
	fs := flag.NewFlagSet("receive", flag.ContinueOnError)
	dir := fs.String("dir", "", "managed final destination directory")
	partialDir := fs.String("partial-dir", "", "private partial staging root directory")
	txID := fs.String("tx", "", "transfer id")
	secret := fs.String("secret", "", "croc shared secret")
	relay := fs.String("relay", "", "optional relay address (empty = croc default public relay)")
	relayPass := fs.String("relay-password", models.DEFAULT_PASSPHRASE, "relay password (defaults to croc's public relay passphrase)")
	noLocal := fs.Bool("no-local", true, "disable local LAN discovery")
	expectedSize := fs.Int64("expected-size", 0, "expected file size for preflight disk check")
	expectedSHA := fs.String("expected-sha256", "", "optional expected SHA-256")
	if err := fs.Parse(args); err != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "bad_args", Error: err.Error()})
		return 2
	}
	if *dir == "" || *partialDir == "" || *txID == "" || *secret == "" {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "bad_args", Error: "--dir, --partial-dir, --tx, and --secret required"})
		return 2
	}
	// Reject path traversal in txID
	safeTx := filepath.Base(*txID)
	if safeTx == "" || safeTx == "." || safeTx == ".." || safeTx != *txID {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "bad_tx", Error: "invalid transfer id"})
		return 2
	}
	if err := os.MkdirAll(*dir, 0o700); err != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "dir_error", Error: err.Error()})
		return 1
	}
	stage := filepath.Join(*partialDir, safeTx)
	if err := os.MkdirAll(stage, 0o700); err != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "dir_error", Error: err.Error()})
		return 1
	}
	if *expectedSize > 0 {
		free, err := freeDiskBytes(stage)
		if err != nil {
			em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "disk_query", Error: err.Error()})
			return 1
		}
		need := uint64(*expectedSize) + safetyMargin(uint64(*expectedSize))
		if free < need {
			em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "low_disk", FreeBytes: free, NeedBytes: need, Error: fmt.Sprintf("need %d bytes free, have %d", need, free)})
			return 3
		}
	}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	startCancelListener(cancel)

	relayAddr := *relay
	if relayAddr == "" {
		relayAddr = models.DEFAULT_RELAY
	}
	opts := croc.Options{
		IsSender:         false,
		SharedSecret:     *secret,
		RelayAddress:     relayAddr,
		RelayPassword:    *relayPass,
		PublicRelay:      *relay == "",
		DisableLocal:     *noLocal,
		NoPrompt:         true,
		Overwrite:        true, // safe: isolated per-transfer staging dir only
		NoUpdateCheck:    true,
		DisableClipboard: true,
		Quiet:            true,
		OutDir:           stage,
		Curve:            pakekey.DefaultCurve,
	}
	c, err := croc.NewCtx(ctx, opts)
	if err != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "croc_init", Error: err.Error()})
		return 1
	}
	em.emit(Event{Event: "started", Role: "receive", TxID: *txID, Total: *expectedSize})
	stopMon := make(chan struct{})
	go monitorProgress(ctx, stopMon, em, "receive", *txID, c, *expectedSize, "")
	recvErr := c.Receive()
	close(stopMon)

	if ctx.Err() != nil {
		em.emit(Event{Event: "cancelled", Role: "receive", TxID: *txID})
		return 130
	}
	if recvErr != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "transfer_failed", Error: recvErr.Error()})
		return 1
	}

	// Find the single received file or folder root inside isolated staging dir.
	entries, err := os.ReadDir(stage)
	if err != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "stage_read", Error: err.Error()})
		return 1
	}
	var stagedPath, stagedName string
	for _, e := range entries {
		if stagedPath != "" {
			em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "unexpected_multi", Error: "expected one file or folder in staging"})
			return 1
		}
		stagedName = e.Name()
		stagedPath = filepath.Join(stage, stagedName)
	}
	if stagedPath == "" {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "missing_output", Error: "no file received into staging"})
		return 1
	}
	receivedInfo, err := os.Lstat(stagedPath)
	if err != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "missing_output", Error: err.Error()})
		return 1
	}
	var sum string
	var n int64
	if receivedInfo.IsDir() {
		n, _, _, err = directoryStats(stagedPath)
		if err != nil {
			em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "invalid_bundle", Error: err.Error()})
			return 1
		}
		if *expectedSize > 0 && n != *expectedSize {
			em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "size_mismatch", Error: "received folder size did not match expected"})
			return 5
		}
	} else if receivedInfo.Mode().IsRegular() {
		sum, n, err = fileSHA256(stagedPath)
		if err != nil {
			em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "hash_error", Error: err.Error()})
			return 1
		}
		if *expectedSHA != "" && !strings.EqualFold(sum, strings.TrimSpace(*expectedSHA)) {
			em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "hash_mismatch", SHA256: sum, Error: "received SHA-256 did not match expected"})
			return 5
		}
	} else {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "invalid_bundle", Error: "received entry is not a file or folder"})
		return 1
	}
	finalPath, err := uniqueDestPath(*dir, stagedName)
	if err != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "dest_error", Error: err.Error()})
		return 1
	}
	if err := os.Rename(stagedPath, finalPath); err != nil {
		em.emit(Event{Event: "error", Role: "receive", TxID: *txID, Code: "move_error", Error: err.Error()})
		return 1
	}
	_ = os.Remove(stage)
	em.emit(Event{
		Event:     "completed",
		Role:      "receive",
		TxID:      *txID,
		File:      filepath.Base(finalPath),
		FinalPath: finalPath,
		Bytes:     n,
		Total:     n,
		Percent:   100,
		SHA256:    sum,
	})
	return 0
}

func main() {
	// Reserve real stdout exclusively for clean JSONL events; mute croc's terminal chatter.
	realOut := os.Stdout
	devNull, err := os.OpenFile(os.DevNull, os.O_WRONLY, 0)
	if err == nil {
		os.Stdout = devNull
		logger.SetOutput(devNull)
	}
	logger.SetLevel("error")
	em := &emitter{w: realOut}
	if len(os.Args) < 2 {
		em.emit(Event{Event: "error", Code: "bad_args", Error: "usage: crocshare-worker <preflight|send|receive> [flags]"})
		os.Exit(2)
	}
	var code int
	switch os.Args[1] {
	case "preflight":
		code = cmdPreflight(em, os.Args[2:])
	case "send":
		code = cmdSend(em, os.Args[2:])
	case "receive":
		code = cmdReceive(em, os.Args[2:])
	default:
		em.emit(Event{Event: "error", Code: "bad_args", Error: "unknown subcommand: " + os.Args[1]})
		code = 2
	}
	os.Exit(code)
}

package main

import (
	"os"
	"path/filepath"
	"testing"
)

func TestDirectoryStatsIncludesNestedFilesAndEmptyFolders(t *testing.T) {
	root := t.TempDir()
	if err := os.MkdirAll(filepath.Join(root, "nested", "empty"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "a.txt"), []byte("hello"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "nested", "b.bin"), []byte("world!"), 0o600); err != nil {
		t.Fatal(err)
	}
	total, files, dirs, err := directoryStats(root)
	if err != nil {
		t.Fatal(err)
	}
	if total != 11 || files != 2 || dirs != 3 {
		t.Fatalf("got total=%d files=%d dirs=%d", total, files, dirs)
	}
}

func TestDirectoryStatsAcceptsEmptyRoot(t *testing.T) {
	root := t.TempDir()
	total, files, dirs, err := directoryStats(root)
	if err != nil || total != 0 || files != 0 || dirs != 1 {
		t.Fatalf("empty root: total=%d files=%d dirs=%d err=%v", total, files, dirs, err)
	}
}

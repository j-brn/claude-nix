package cliproxy

import (
	"context"
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"time"

	log "github.com/sirupsen/logrus"

	coreauth "github.com/router-for-me/CLIProxyAPI/v7/sdk/cliproxy/auth"
	"github.com/router-for-me/CLIProxyAPI/v7/sdk/cliproxy/usage"
)

const (
	takeBackDir      = "takeback"
	takeBackInterval = 2 * time.Second
	usageDir         = "../claude-gateway-usage/raw"
)

// startGatewayLocal starts the parts that claude-gateway adds to the service: the poller, which ends with ctx,
// and the usage sink, which stays registered for the life of the process.
func startGatewayLocal(ctx context.Context, manager *coreauth.Manager) {
	if os.Getenv("CLAUDE_GATEWAY_STATS") == "1" {
		usage.RegisterNamedPlugin("claude-gateway", &usageSink{})
	}

	go pollTakeBack(ctx, manager)
}

func pollTakeBack(ctx context.Context, manager *coreauth.Manager) {
	ticker := time.NewTicker(takeBackInterval)
	defer ticker.Stop()

	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			takeBackAccounts(ctx, manager)
		}
	}
}

// takeBackAccounts ends the cooldown of each account whose file name claude-gateway put into takeBackDir.
// The file of an unknown account stays, so that claude-gateway sees that nothing happened.
func takeBackAccounts(ctx context.Context, manager *coreauth.Manager) {
	entries, err := os.ReadDir(takeBackDir)
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		log.Warnf("take-back: %v", err)
	}

	for _, entry := range entries {
		name := entry.Name()

		if !entry.Type().IsRegular() || filepath.Ext(name) != ".json" {
			continue
		}

		account, _, err := manager.ResetQuota(ctx, name)
		if err != nil {
			log.Warnf("take-back of %s: %v", name, err)
			continue
		}

		if account == nil {
			continue
		}

		if err := os.Remove(filepath.Join(takeBackDir, name)); err != nil && !errors.Is(err, fs.ErrNotExist) {
			log.Warnf("take-back: %v", err)
		}
	}
}

var claudeSession = regexp.MustCompile(`^(claude:[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})(?::|$)`)

// usageLine is one line of a day's file, which claude-gateway-stats reads.
type usageLine struct {
	Time         int64  `json:"t"`
	Auth         string `json:"auth"`
	Provider     string `json:"provider"`
	Model        string `json:"model"`
	Input        int64  `json:"in"`
	Output       int64  `json:"out"`
	CacheRead    int64  `json:"cr"`
	CacheWrite   int64  `json:"cw"`
	Unclassified int64  `json:"un"`
	SessionID    string `json:"sid"`
	OK           bool   `json:"ok"`
}

// usageSink writes one line per upstream call. It needs no lock, since the usage manager calls it from one goroutine.
type usageSink struct {
	failed bool
}

// HandleUsage implements usage.Plugin.
func (s *usageSink) HandleUsage(_ context.Context, record usage.Record) {
	err := s.write(record)
	if err != nil && !s.failed {
		log.Warnf("usage statistics: %v", err)
	}

	s.failed = err != nil
}

func (s *usageSink) write(record usage.Record) error {
	// The time of writing, not of the request, so that a day's file no longer changes once the day is over.
	now := time.Now().UTC()
	tokens := record.Detail.TokenBreakdown

	// The client chooses this text, so only the id of a Claude Code session is kept.
	var sessionID string

	if match := claudeSession.FindStringSubmatch(record.SessionID); match != nil {
		sessionID = match[1]
	}

	line, err := json.Marshal(usageLine{
		Time:         now.Unix(),
		Auth:         record.AuthID,
		Provider:     record.Provider,
		Model:        record.Model,
		Input:        tokens.Input.UncachedTokens,
		Output:       tokens.Output.TotalTokens,
		CacheRead:    tokens.Input.CacheReadTokens,
		CacheWrite:   tokens.Input.CacheWriteTokens,
		Unclassified: tokens.UnclassifiedTokens,
		SessionID:    sessionID,
		OK:           !record.Failed,
	})
	if err != nil {
		return err
	}
	line = append(line, '\n')

	// The failed write may have left a part of its line.
	if s.failed {
		line = append([]byte{'\n'}, line...)
	}

	if err := os.MkdirAll(usageDir, 0o700); err != nil {
		return err
	}

	file, err := os.OpenFile(filepath.Join(usageDir, now.Format(time.DateOnly)+".jsonl"), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	_, err = file.Write(line)

	return errors.Join(err, file.Close())
}

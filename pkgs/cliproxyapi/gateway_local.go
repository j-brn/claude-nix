package cliproxy

import (
	"context"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"time"

	log "github.com/sirupsen/logrus"

	coreauth "github.com/router-for-me/CLIProxyAPI/v7/sdk/cliproxy/auth"
)

const (
	takeBackDir      = "takeback"
	takeBackInterval = 2 * time.Second
)

// startGatewayLocal starts the parts that claude-gateway adds to the service. They end with ctx.
func startGatewayLocal(ctx context.Context, manager *coreauth.Manager) {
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

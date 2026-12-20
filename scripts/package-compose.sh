#!/usr/bin/env bash
# Usage: scripts/package-compose.sh BINARY VERSION OUTPUT_DIR [--test-key PUB.pem]
set -euo pipefail
source "$(dirname -- "${BASH_SOURCE[0]}")/package-home.sh"
kit=compose
package_kit "$@"

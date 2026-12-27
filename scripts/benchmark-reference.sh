#!/usr/bin/env bash
# Build the pre-optimization implementation with the same full-request counter.
set -euo pipefail
cd "$(dirname "$0")/.."
ref=5acf17beaa7d2c25bc5273894e582c6111f7c606
mkdir -p target
base=$(mktemp -d "$PWD/target/benchmark.XXXXXXXX")
trap 'rm -r -- "$base"' EXIT
git archive "$ref" | tar xf - -C "$base"
cp src/metrics.rs "$base/src/"
python3 - "$base" <<'PY'
from pathlib import Path
import sys
src=Path(sys.argv[1])/'src'
def replace(file,old,new):
    p=src/file
    text=p.read_text()
    assert text.count(old)==1
    p.write_text(text.replace(old,new))
replace('main.rs','mod config;', '#[cfg(feature="query-metrics")]\nmod metrics;\nmod config;')
replace('store.rs','        db.busy_timeout(Duration::from_secs(3)).db()?;',
        '        crate::metrics::attach(&db);\n        db.busy_timeout(Duration::from_secs(3)).db()?;')
replace('server/operator.rs','    let mut db = ade.db.lock()',
        '    let _metrics=(call.name=="state").then(crate::metrics::begin);\n    let mut db = ade.db.lock()')
p=src/'store/dashboard.rs'
s=p.read_text().split('#[cfg(feature = "query-metrics")]\nmod metrics')[0]
p.write_text(s.replace('    #[cfg(feature = "query-metrics")]\n    let _measurement = metrics::begin(conn);\n',''))
PY
cargo build --locked --release --manifest-path "$base/Cargo.toml" --features query-metrics --target-dir "$PWD/target/bench-ref"
echo "Baseline binary is target/bench-ref/release/budeul-ade"

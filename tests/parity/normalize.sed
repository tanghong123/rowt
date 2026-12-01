# The nondeterministic-field mask (PORTING.md §6, Phase 0 deliverable).
#
# Every rule here names a field that legitimately differs between two runs of
# the SAME implementation. Without them a read-only diff cries wolf on every
# clock tick and the harness becomes noise you learn to ignore.
#
# A rule earns its place by showing up in `parity mask` — do not add one
# speculatively, and never widen one to paper over a real difference.
#
# Run-scoped paths are substituted by bin/parity before this file is applied.

# Wall-clock stamps: '2026-08-08 20:41:07' and the audit log's '+0800' variant.
s/[0-9]\{4\}-[0-9][0-9]-[0-9][0-9] [0-9][0-9]:[0-9][0-9]:[0-9][0-9] [+-][0-9]\{4\}/<TS>/g
s/[0-9]\{4\}-[0-9][0-9]-[0-9][0-9] [0-9][0-9]:[0-9][0-9]:[0-9][0-9]/<TS>/g

# `rowt doctor` stamps its header to the MINUTE — the one stamp in the matrix
# without seconds, so the rule above misses it, and two runs that straddle a
# minute boundary would differ on nothing else. Anchored to that header.
s/^\(rowt doctor (read-only) — \)[0-9]\{4\}-[0-9][0-9]-[0-9][0-9] [0-9][0-9]:[0-9][0-9]$/\1<TS>/

# Process identity: pids move every run, and the audit context embeds them.
s/pid=[0-9][0-9]*/pid=<PID>/g
s/ppid=[0-9][0-9]*/ppid=<PID>/g
s/(pid [0-9][0-9]*)/(pid <PID>)/g
# rowt #s41: the same pid in `status --json`.
s/"pid": [0-9][0-9]*/"pid": <PID>/g

# Elapsed time reported by an operation ('rc=0 (3s)').
s/rc=\([0-9-]*\) ([0-9][0-9]*s)/rc=\1 (<DUR>s)/g

# `rowt report` names its saved file after the wall clock, so the FILENAME
# varies between runs and not just the contents — this rule has to apply to the
# fsstate listing too, which is why it matches the bare name anywhere.
s/diag-[0-9]\{8\}-[0-9]\{6\}\.txt/diag-<TS>.txt/g

# Temp files created per run. Only the volatile PREFIX is masked — matching
# through to the end of the token would swallow the rest of the path too, and
# a file written to the wrong place inside the sandbox would then be invisible.
s#/tmp/[A-Za-z0-9_.-]*\.[A-Za-z0-9]\{6,\}#<TMP>#g
s#/var/folders/[^ ]*/T/*[A-Za-z0-9._-]*#<TMP>#g

# A subscription fetch, which the two implementations make with two different
# HTTP clients: bin/rowt hands the URL to vless-parse.py, which dials it with
# urllib inside the interpreter and so never touches a PATH shim, while rowt-rs
# runs curl and is recorded. Same request either way; the client is not what any
# gate is asking about. Scoped to the FIXTURE URL — a closed local port both
# sides fail against — so a real curl anywhere else still shows up in the trace.
/^curl .* -- http:\/\/127\.0\.0\.1:9\//d

# host.running (PR #5) is `cksum < host.json`, and host.json names the config
# dir, so the CRC is the sandbox's own, and so is the byte count: the sandbox's
# path is as long as the Mac's TMPDIR makes it, and a recording is compared on
# other Macs (found replaying on a second one). host.json itself is compared
# in the config tree. Only that file is a bare "<number> <number>" line.
s/^[0-9]\{1,10\} [0-9]\{1,\}$/<CRC> <LEN>/

# The rest is what differs from Mac to Mac rather than run to run, so a
# recording made on one compares on another.
#
# The user's launchd domain is the Mac's own uid, as a path
# (`launchctl print gui/<uid>/…`) or a word (`launchctl bootstrap gui/<uid> …`).
s#gui/[0-9][0-9]*\([/ ]\)#gui/<UID>\1#g
s#gui/[0-9][0-9]*$#gui/<UID>#
# `report` and `doctor` write the Mac's macOS version, architecture and login
# shell, none of which the sandbox stands in for. Each still has to be there.
s#^macOS:     [0-9][0-9.]*  [a-z0-9_]*  shell=/[^ ]*$#macOS:     <OS>  <ARCH>  shell=<SHELL>#
s#^system   macOS [0-9][0-9.]* .* · brew \(.*\) · shell [^ ]*$#system   macOS <OS> <ARCH> · brew \1 · shell <SHELL>#

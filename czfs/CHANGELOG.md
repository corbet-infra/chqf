# Changelog

## 0.1.1 (first binary release)

- The first release published as files: the static `czfs` binary and the `contrib/` helper scripts as one tarball (the version 0.1.0 tag was a tag of the source only). No change of behaviour.

## 0.1.0 (tag; no binary release yet)

- `czfs plan converge` and `czfs plan reset`: dataset shape and ownership convergence, instance disks, the partition-layout check.
- `czfs zil-sample collect|report|run`: ZIL synchronous-write sampling, the byte-equal report formatter and the binary-over-stdin ssh transport.
- `czfs guard-proof`: the immutable volume-root guard proof behind a testable system trait.
- `contrib/znapzend`, `contrib/scrub`, `contrib/views`: the shell helpers, each with its test.

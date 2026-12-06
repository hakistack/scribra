# Security policy

Scribra is designed to render **untrusted templates** inside a sandbox. The
threat model, the guarantees and their limits are described in
[docs/security-model.md](docs/security-model.md).

## Supported versions

Until 1.0, only the latest released version receives security fixes.

## Reporting a vulnerability

Please do **not** open a public issue for a vulnerability. Use GitHub's
private vulnerability reporting ("Report a vulnerability" in the Security tab
of the repository) and include:

- the Scribra version and enabled features,
- a minimal template (and model/configuration) that reproduces the problem,
- the observed impact (crash, hang, memory exhaustion, sandbox escape,
  information disclosure).

We aim to acknowledge reports within 7 days and to publish a fix and an
advisory once a patched release is available.

## In scope

- Panics, aborts, stack overflows or hangs reachable from template source or
  model data with the default or documented limits.
- Bypasses of `Limits`, `Capabilities` or the `FileSystemLoader` root.
- Unbounded memory growth not covered by a documented limit.

## Out of scope

- Behavior of host functions registered by the embedding application (they
  are trusted code).
- Resource use when the embedder disables limits (`Limits::unlimited()`).

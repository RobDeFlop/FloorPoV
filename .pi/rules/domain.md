# Domain

Follow the accepted workspace and recording decisions. Confirm dependencies
before changing manifests. Keep decisions independent of rendering and hardware.
Track one active controller and make ownership of session IDs, retries and final
events explicit. Exercise failure, cancellation, stale notifications and restart.

Validate paths, log entries, API responses and permissions at the boundary.
Cap memory growth and document overflow. Test malformed parser inputs and sequence
invariants. Keep secrets and personal data out of output. Preserve serialization
contracts or document migration and recovery. Avoid partially applied writes.

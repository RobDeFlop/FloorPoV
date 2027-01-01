# Capture

Separate observations on one setup from claims about other GPUs or drivers.
For device claims follow docs/spikes/README.md. Record versions, timing, duration,
transfer paths and limits. Account for CPU copies, queue pressure and dropped frames.
Keep audio callbacks free of blocking operations. Isolate unsafe operations and
document the guarantees each needs. Handle disappearing devices and permissions.

Never operate the user's running client. Obtain explicit consent before trials
that open windows, take focus, capture, play audio or activate devices. Use synthetic
fixtures and redact identifiable details. Keep live qualification opt-in.

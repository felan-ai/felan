# Felan Voice

`@felan-ai/voice-app` runs the call engine and voice control server in a separate background process. Felan starts it through its installed voice host. Terminal and TUI front ends connect over the voice protocol.

The app attaches to the session daemon. It never starts that daemon or stores login tokens.

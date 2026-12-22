# Setup adds no Craft Anything server to Hermes when Craft runs Hermes over ACP

What changed: when a Hermes AI in Craft has ACP on (`acp = true`), `craft-anything-cli setup --client hermes` and the `setup_apply` tool (in the MCP server and the app) add no `craft-anything` server to the Hermes profile and remove the one an older setup added. When a one-shot Hermes AI uses the same Hermes profile, setup keeps the server, because that AI needs it, and warns about the clash. `doctor` and the `setup_doctor` tool no longer ask for that server, and warn when it is there.
Why: over ACP, Craft gives Hermes its own server in each session. The static server did not connect in those sessions, and the model called it first and lost time.
How to change it back: turn ACP off for the Hermes AI (remove `acp = true`), then run `craft-anything-cli setup --client hermes` again, or add the server to the Hermes profile by hand.

# card 1449: the e2e image of the branch plus the headless Wayland host of
# card 1441 (sway) and its tools: grim (screencopy) and jq.
FROM vmlab-e2e-card-1449
RUN apt-get update && apt-get install -y --no-install-recommends sway grim wl-clipboard jq \
 && rm -rf /var/lib/apt/lists/*
ENTRYPOINT []

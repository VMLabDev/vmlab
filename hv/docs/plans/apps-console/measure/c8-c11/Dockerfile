# card 1441: the e2e image of the branch plus a headless Wayland compositor
# (sway) and its tools: wtype (virtual keyboard), grim (screencopy) and
# wl-clipboard (data control).
FROM vmlab-e2e-card-1441
RUN apt-get update && apt-get install -y --no-install-recommends sway wtype grim wl-clipboard jq \
 && rm -rf /var/lib/apt/lists/*
ENTRYPOINT []

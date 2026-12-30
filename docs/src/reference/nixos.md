# NixOS options

These are the options of the flake's NixOS modules. `nixosModules.default` declares `claude.*`, `nixosModules.usage-hub` declares `services.claude-usage-hub.*`, and `nixosModules.review-relay` declares `services.claude-review-relay.*`. The search finds an option by its full name, such as `services.claude-usage-hub.port`.

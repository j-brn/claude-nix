# The directories where agenix, sops-nix and other key deployments put decrypted secrets, masked in units
# whose clients are jailed sessions. Each is optional, so a host without it still starts the unit.
[
  "-/run/agenix"
  "-/run/agenix.d"
  "-/run/keys"
  "-/run/secrets"
  "-/run/secrets.d"
  "-/run/secrets-for-users"
  "-/run/secrets-for-users.d"
]

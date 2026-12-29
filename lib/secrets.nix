# Paths with secrets of other programs, among them core dumps and journal, whose crash entries hold environments.
# Masked in units whose clients are jailed sessions; each is optional, so a host without it still starts them.
[
  "-/run/agenix"
  "-/run/agenix.d"
  "-/run/keys"
  "-/run/secrets"
  "-/run/secrets.d"
  "-/run/secrets-for-users"
  "-/run/secrets-for-users.d"
  "-/var/lib/systemd/coredump"
  "-/var/log/journal"
  "-/run/log/journal"
]

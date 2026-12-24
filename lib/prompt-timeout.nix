# The default and maximum of `promptTimeout` in seconds, and the Bash tool timeout that outlasts a prompt of that length.
{
  default = 120;
  max = 570;
  callTimeout = promptTimeout: toString (promptTimeout + 30);
}

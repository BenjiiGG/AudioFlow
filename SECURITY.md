# Security

## Reporting a problem

Please do not open a public issue for a vulnerability. Use **Security → Report a
vulnerability** in this repository, which only the maintainers can read. Include
the version, what an attacker would need and, if you can, how to reproduce it.

This is a small project maintained in spare time: there is no guaranteed response
time and no reward programme.

## Supported versions

Only the latest release receives fixes.

## What to expect from the program

- It runs with your user's permissions and never asks for administrator rights,
  except when you install a virtual cable: then it is the official installer of
  VB-Audio that asks, after AudioFlow has checked its digital signature.
- It installs no drivers, services or scheduled tasks. It starts with Windows only
  if you tick the option.
- It opens no network ports.
- Downloads from MyInstants use HTTPS, are limited in size, are only accepted from
  the sounds folder of that site and must decode as audio.
- Files made by others (sounds, shared profiles) are parsed in Rust without
  `unsafe` code of our own. Shared profiles are limited in size and never activate a
  device by themselves.
- `unsafe` is used for Windows calls, in `audioflow-windows` and in the tests that
  press real keys.

## Checking a download

Each release includes `SHA256SUMS.txt`. The programs are not signed with a
certificate yet, so that is the way to know that a file is the published one.

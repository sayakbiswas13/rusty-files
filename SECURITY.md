# Security

Rusty Files handles your files and includes an optional elevated service, so security reports are taken seriously.

## Reporting a problem

Please do **not** open a public issue. Use GitHub's private reporting instead: on the repository page open
**Security**, then **Report a vulnerability**. Include what you found, how to reproduce it, and your Windows build.

## What is in scope

- Anything that lets the app delete, overwrite or move files without the user asking for it.
- The `bolt-service` named pipe: bypassing its access checks, reaching it from the network, making it write,
  delete or execute anything, or learning about files the caller cannot access.
- Problems in the installer scripts.

Only the latest commit on `main` is supported.

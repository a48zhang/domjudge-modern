# Venue print proxy

Run at the venue with an API token assigned the Print role. The agent claims an existing contest queue job, sends the submitted bytes to a configured local command's stdin, and acknowledges the command result. A claim is not reprinted following an acknowledgement error; if the outcome cannot be established, the agent exits and the job remains claimed for venue staff.

```sh
DOMJUDGE_PRINT_BASE=https://contest.example \
DOMJUDGE_PRINT_CONTEST_ID=<contest-uuid> \
DOMJUDGE_PRINT_TOKEN=<print-role-api-token> \
DOMJUDGE_PRINT_COMMAND=/usr/bin/lp \
DOMJUDGE_PRINT_ARGS_JSON='["-d","venue-printer"]' \
domjudge-print-agent
```

`--once` processes at most one available job. The command is executed directly without shell evaluation; use an executable wrapper if the venue needs its own filter pipeline. Exit zero means the command accepted the source for printing. Physical completion remains handled by the venue spooler. The integration test uses localhost and `tee` into a temporary file, never a printer.

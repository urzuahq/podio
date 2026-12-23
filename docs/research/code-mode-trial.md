# Code mode against scripts in the shell: a small trial

On 2026-12-23, fresh agents on one model (Claude Sonnet 5.6) each did one job once, told to use only the shell or only code mode. Two jobs, twice each way. The times run from the prompt to the answer.

- **Job A, files:** over two repos, count the Markdown files and lines, check every relative link, and find the longest source files. All of it is on the machine.
- **Job B, network:** over five repos, take the last six merged pull requests and work out the median time to merge, the largest one and how many had line comments. It takes 33 calls to GitHub.

| Run | Total | Time in tools | Steps | Characters back to the agent | Tokens read |
|---|---|---|---|---|---|
| A, code mode | 11.7 s, 11.0 s | 0.7 s, 0.4 s | 1, 1 | 878, 482 | 96k, 96k |
| A, shell | 9.0 s, 80.3 s | 1.2 s, 72.9 s | 1, 1 | 473, 539 | 95k, 95k |
| B, code mode | 20.5 s, 16.3 s | 14.3 s, 10.5 s | 1, 1 | 1,031, 991 | 96k, 96k |
| B, shell | 61.8 s, 41.8 s | 50.6 s, 33.5 s | 2, 1 | 24,036, 23,654 | 162k, 103k |

Every run gave the same answers, except that code mode counted a last line with no line break that `wc` doesn't.

## What it shows

- **Over the network, code mode took 16 to 20 seconds against 42 to 62.** The programs asked GitHub for everything at once and sent back about 1,000 characters instead of 24,000.
- **On local files there is no clear winner.** The faster shell script beat both cells by about two seconds; the slower one took over a minute. What the agent writes matters more than where it runs.
- **It is a small trial:** two runs of each, one model, one machine. It says what these agents did, not what the best script could do.

## The first trial

Earlier the same day the same jobs went the other way. Code mode took 75 and 74 seconds on job A, against 12 and 9 in the shell, and 20 and 69 on job B, against 41 and 57. Bash was running the whole `~/.bashrc` before every command, because it takes a socket on stdin for a remote login. Sixty file reads took over 7 seconds, and take 4 ms since that was fixed. Those agents ran as subagents, so their totals aren't comparable to the ones above to the second.

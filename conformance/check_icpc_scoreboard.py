"""Compare the two scoreboard projections for the completed synthetic fixture."""
import json
import os
import sys
import urllib.request

fixture = 'icpc-fixture'
official = json.load(open(sys.argv[1], encoding='utf8'))
base = os.environ.get('DJ_SMOKE_BASE', 'http://127.0.0.1:9000')
with urllib.request.urlopen(f'{base}/api/ccs/contests/{fixture}/scoreboard', timeout=10) as response:
    actual = json.load(response)


def projection(scoreboard):
    return [
        (
            row['rank'],
            row['team_id'],
            row['score']['num_solved'],
            row['score']['total_time'],
            [(p['problem_id'], p['solved'], p.get('time')) for p in row['problems']],
        )
        for row in scoreboard['rows']
    ]


expected = [(1, '10000000-0000-7000-8000-000000000004', 1, 42,
             [('10000000-0000-7000-8000-000000000005', True, 42)])]
assert projection(official) == expected, official
assert projection(actual) == expected, actual
print('Passed: official ICPC Tools and the CCS scoreboard agree on rank, solved, score and problem time.')

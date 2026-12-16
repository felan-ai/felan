# Writes the prompt of a port unit of the third sync with main from the preamble in _common.md.
# Run from the repository root:
#   exec(open("migration/prompts/_sync3.py").read()); build(key, slot, turns, scope, others, task)
# The prompt keeps the placeholder <worktree>. The coordinating session names the worktree when it starts the unit.
ORIGINAL = '4706dedd'


def build(key, slot, turns, scope, others, task):
    text = open('migration/prompts/_common.md').read()
    text = text[text.index('---\n') + 4:].lstrip('\n')
    claim = 'Claim session task @TASK@ first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.'
    assert text.count(claim) == 1
    text = text.replace(claim, 'Do not use the session task tools: the task graph is full. Your final message is the report. Do not ask questions: pick the most reasonable option, continue, and list each assumption in the report.')
    reading = 'Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in docs/rust/DECISIONS.md, and the table "Units of the last stage" in migration/MAP.md.'
    assert text.count(reading) == 1
    text = text.replace(reading, 'Then read ADR-021, ADR-033, ADR-038 and ADR-050 in docs/rust/DECISIONS.md, the section "The original leaves the branch, and the third sync" of migration/MAP.md, and the rows of migration/research/main-sync3-felan.md that your task names. That note is a source review of main\'s commits `92bcfcc8..%s`: its TypeScript paths and line numbers are those of `original/`, which is at `%s`, and its Rust line numbers are from before this round, so find the code again.' % (ORIGINAL, ORIGINAL))
    other = '- Other tasks work in this worktree at the same time.'
    assert text.count(other) == 1
    text = text.replace(other, '- ' + others + ' If a build fails in a crate that is not yours, that unit is in the middle of an edit: wait two minutes and build again, up to five times, and do not edit the crate. Build with `--locked`.\n' + other)
    for old, new in (('@KEY@', key), ('@LOWER@', key.lower()),
                     ('@SLOT@', str(slot)), ('@SCOPE@', scope), ('@TURNS@', str(turns)), ('@STOP@', str(turns - 14))):
        assert old in text, old
        text = text.replace(old, new)
    assert '@' not in text.replace('@felan-ai', '').replace('@earendil-works', ''), 'unreplaced placeholder'
    out = text.rstrip('\n') + '\n\n## Task: ' + task.strip('\n') + '\n'
    open('migration/prompts/%s.md' % key, 'w').write(out)
    print(key, len(out))

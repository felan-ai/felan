# Writes the prompt of a port unit of the second sync with main: the preamble of an earlier unit (PF3h.md)
# with the unit's scope, the other units, the budget and the task. Run from the repository root:
#   exec(open("migration/prompts/_sync2.py").read()); build(unit, lower, owns, others, turns, task)
import sys
import os
W=os.environ.get('FELAN_PORT','.')
src=open(W+'/migration/prompts/PF3h.md').read()
pre=src[:src.index('## Task')]
def build(unit, lower, owns, others, turns, task, slot=None):
    p=pre.replace('unit PF3h of the Rust port','unit %s of the Rust port' % unit,1)
    a=p.index('Then read ADR-021'); b=p.index('\n',a)
    p=p[:a]+'Then read ADR-021, ADR-033, ADR-038 and ADR-040 in docs/rust/DECISIONS.md, and the section "Second sync with main" of migration/MAP.md.'+p[b:]
    a=p.index('- You own only:'); b=p.index('\n',a)
    p=p[:a]+'- You own only: '+owns+' Do not edit migration/MAP.md, migration/BUGS.md, migration/HANDOFF.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, migration/research, any manifest or lockfile unless your scope names it, any recording you did not make, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it with the file, the line and the change you would make.'+p[b:]
    a=p.index('- Two other units work in this worktree'); b=p.index('\n',a)
    p=p[:a]+'- '+others+' If a build fails in a crate that is not yours, that unit is in the middle of an edit: wait two minutes and build again, up to five times, and do not edit the crate. Build with `--locked`. Every HTTP client is built through the crate `felan-tls`.'+p[b:]
    assert p.count('/tmp/felan-rust-target/pf3h')==1; p=p.replace('/tmp/felan-rust-target/pf3h','/tmp/felan-rust-target/'+lower)
    old='- Expected values come from running the original under Node 22. Never write an expected value by hand. The TypeScript workspace is built. Do not run pnpm install or pnpm build.'
    assert old in p
    p=p.replace(old, old+' The TypeScript sources of this worktree are main at `92bcfcc8`, merged on 2026-12-12: `@felan-ai/felan` 0.43.1, the daemon 0.9.1, Pi 1.10.0. Pi 1.8.0, which the Rust crates copied until now, is unpacked under `/tmp/ra-out/sync2/pi-1.8.0` beside `/tmp/ra-out/sync2/pi-1.10.0` for reading a diff; the build runs the installed 1.10.0.\n- The merged original can install add-ons at the start of its daemon and can find a Claude Code or Antigravity program of this machine\'s user. The comparison tools deny that (`FELAN_DEPENDENCY_INSTALLS=deny`, stand-ins for `claude` and `agy` first on `PATH`). A recorder you write does the same: it never lets either build reach the network, a real installer, or a program outside its fixture.')
    a=p.index('A run of the store check'); b=p.index('\n',a)
    p=p[:a]+'Do not use Docker in this unit: no `docker run`, no store check, no Linux check. Never read, list or mount a Docker volume whose name starts with `felan-store-copy-`, and never read a directory under /tmp or /private/tmp whose name starts with `felan-store-copy`.'+p[b:]
    if slot is not None:
        if type(slot) is not int or not 1 <= slot <= 9:
            raise ValueError('slot must be an integer from 1 to 9')
        a=p.index('- The comparison tools use fixed directories and their timing suffers under load.'); b=p.index('\n',a)
        p=p[:a]+('- Export `FELAN_COMPARE_SLOT=%d` in every shell that runs a comparison or `run.mjs`, so your runs do not collide with others. Then check each change with `node migration/tools/verify/run.mjs fast` and the comparisons it affects with `node migration/tools/verify/run.mjs affected`. Both use slot %d and the output directory `/tmp/felan-verify-slot%d`. Never use another slot, and never run the `full` or `perf` tier. See `migration/AGENTS.md` for fixed-port limits.' % (slot, slot, slot))+p[b:]
    assert p.count('at most 100 assistant turns')==1; p=p.replace('at most 100 assistant turns','at most %d assistant turns' % turns).replace('By turn 86 stop','By turn %d stop' % (turns-14)).replace('By turn 80 stop starting work','By turn %d stop starting work' % (turns-16))
    assert 'PF3h' not in p and 'pf3h' not in p
    out=p.rstrip('\n')+'\n\n'+task.strip('\n')+'\n'
    open(W+'/migration/prompts/%s.md' % unit,'w').write(out)
    print(unit, len(out))

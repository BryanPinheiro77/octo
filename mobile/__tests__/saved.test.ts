import type { AgentView, SavedView, UsageEntry } from '../src/core/protocol';
import { inView, matching } from '../src/core/views';

function agent(part: Partial<AgentView>): AgentView {
  return {
    id: 1,
    session: 'main',
    name: 'a',
    kind: 'claude',
    state: 'working',
    starting: false,
    activity: '',
    task: '',
    cwd: '/w',
    project: 'acme/web',
    color: '#fff',
    startedAt: 1,
    stateSince: 1,
    turnStarted: 1,
    lastTurn: null,
    branch: null,
    exit: null,
    ...part,
  };
}

const view = (filter: string, sort = 'manual'): SavedView => ({ id: 1, name: 'v', filter, sort });

describe('saved views on the phone follow the rules of the desktop filter', () => {
  const agents = [
    agent({ id: 1, name: 'b', kind: 'claude', state: 'paused' }),
    agent({ id: 2, name: 'a', kind: 'codex', state: 'paused', race: 7, branch: 'x' }),
    agent({ id: 3, name: 'c', kind: 'codex', state: 'working', race: 7, branch: 'y', project: 'lab/infra' }),
    agent({ id: 4, name: 'd', kind: 'claude', state: 'done' }),
  ];
  const ids = (list: AgentView[]) => list.map(item => item.id);

  it('matches states, kinds, projects, races and plan usage like the filter bar', () => {
    const usage: UsageEntry[] = [{ kind: 'claude', windows: [{ label: '5h', used: 70, resetsAt: null }], credits: null, problem: null }];
    expect(ids(matching(agents, view('is:waiting'), null, agents))).toEqual([1, 2]);
    expect(ids(matching(agents, view('agent:codex is:working'), null, agents))).toEqual([3]);
    expect(ids(matching(agents, view('project:lab/infra'), null, agents))).toEqual([3]);
    expect(ids(matching(agents, view('race:open'), null, agents))).toEqual([2, 3]);
    expect(ids(matching(agents, view('usage:>50%'), usage, agents))).toEqual([1, 4]);
    expect(ids(matching(agents, view('usage:>50%'), null, agents))).toEqual([]);
    expect(ids(matching(agents, view('login "no such"'), null, agents))).toEqual([]);
  });

  it('keeps every agent for a view with only a sort and puts the agents in that order', () => {
    expect(ids(inView(agents, view('', 'manual'), null, agents))).toEqual([1, 2, 3, 4]);
    expect(ids(inView(agents, view('is:waiting', 'name'), null, agents))).toEqual([2, 1]);
    expect(ids(inView(agents, view('', 'name'), null, agents))).toEqual([2, 1, 3, 4]);
    expect(ids(inView(agents, view('is:done', 'unknown'), null, agents))).toEqual([4]);
  });
});

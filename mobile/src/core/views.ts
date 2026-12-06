import type { AgentView, SavedView, UsageEntry } from './protocol';

type Filter = unknown;

type FilterModule = {
  parseFilter(text: string): Filter;
  filterAgents(agents: AgentView[], filter: Filter, usage: UsageEntry[], everyone: AgentView[]): AgentView[];
};

type FormatModule = {
  SORTS: string[];
  DEFAULT_SORT: string;
  sortAgents(agents: AgentView[], sort: string): AgentView[];
};

const filters: FilterModule = require('../../../desktop/ui/js/filter.js');
const formats: FormatModule = require('../../../desktop/ui/js/format.js');

export function matching(agents: AgentView[], view: SavedView, usage: UsageEntry[] | null, everyone: AgentView[]): AgentView[] {
  return filters.filterAgents(agents, filters.parseFilter(view.filter), usage || [], everyone);
}

export function inView(agents: AgentView[], view: SavedView, usage: UsageEntry[] | null, everyone: AgentView[]): AgentView[] {
  const sort = formats.SORTS.includes(view.sort) ? view.sort : formats.DEFAULT_SORT;
  return formats.sortAgents(matching(agents, view, usage, everyone), sort);
}

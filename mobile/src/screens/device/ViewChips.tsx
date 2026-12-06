import { useMemo } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';

import type { Overview, SavedView, UsageEntry } from '../../core/protocol';
import { matching } from '../../core/views';
import { useStyles } from '../../theme/styles';
import type { Theme } from '../../theme/tokens';
import { mono, sans } from '../../theme/type';
import { Press } from '../../ui/Press';

type Props = {
  views: SavedView[];
  overview: Overview;
  session: string | null;
  usage: UsageEntry[] | null;
  chosen: number | null;
  onPick: (id: number) => void;
};

const styles = (t: Theme) =>
  StyleSheet.create({
    views: { flexGrow: 0, flexShrink: 0 },
    content: { gap: 8, paddingHorizontal: 18, paddingBottom: 14 },
    view: { flexDirection: 'row', alignItems: 'center', gap: 8, height: 32, paddingHorizontal: 12, borderRadius: 999, borderWidth: 1, borderColor: t.borderStrong },
    on: { backgroundColor: t.text, borderColor: t.text },
    name: { ...sans(14, 600), color: t.textMuted },
    nameOn: { ...sans(14, 700), color: t.bg },
    count: { ...mono(12), color: t.textFaint },
    countOn: { color: t.bg, opacity: 0.55 },
    empty: { paddingHorizontal: 18, paddingVertical: 24, alignItems: 'center' },
    emptyText: { ...sans(15, 400, 20), color: t.textMuted, textAlign: 'center' },
  });

export function ViewChips({ views, overview, session, usage, chosen, onPick }: Props) {
  const s = useStyles(styles);
  const counts = useMemo(() => {
    const members = overview.agents.filter(agent => agent.session === session);
    return new Map(views.map(view => [view.id, matching(members, view, usage, overview.agents).length]));
  }, [views, overview, session, usage]);
  return (
    <ScrollView horizontal showsHorizontalScrollIndicator={false} style={s.views} contentContainerStyle={s.content} accessibilityLabel="saved views">
      {views.map(view => {
        const on = view.id === chosen;
        return (
          <Press key={view.id} style={[s.view, on && s.on]} role="tab" selected={on} onPress={() => onPick(view.id)}>
            <Text style={on ? s.nameOn : s.name}>{view.name}</Text>
            <Text style={[s.count, on && s.countOn]}>{String(counts.get(view.id) ?? 0)}</Text>
          </Press>
        );
      })}
    </ScrollView>
  );
}

export function ViewEmpty({ name }: { name: string }) {
  const s = useStyles(styles);
  return (
    <View style={s.empty}>
      <Text style={s.emptyText}>{`No agents match ${name} right now`}</Text>
    </View>
  );
}

import { useState } from 'react';
import { ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { ALL_TEMPLATES, canDescribe, DESCRIBE_NOTE, draftLine, filterTemplates, INSTALL_NOTE, MAX_SENTENCE, nameColor, templateLine } from '../../core/bots';
import type { BotsFeed } from '../../core/bots';
import type { AgentKind, Template, TemplateCategory } from '../../core/protocol';
import { useStore } from '../../core/store';
import { mix } from '../../theme/color';
import { useStyles } from '../../theme/styles';
import { useTheme } from '../../theme/ThemeContext';
import type { Theme } from '../../theme/tokens';
import { CAPS, mono, sans, TIGHT, tracking } from '../../theme/type';
import { Round } from '../../ui/atoms';
import { Button } from '../../ui/Button';
import { Icon } from '../../ui/Icon';
import { Mascot } from '../../ui/Mascot';
import { Note } from '../../ui/Option';
import { Press } from '../../ui/Press';
import { closeSheet, openSheet, SheetFoot, SheetScroll } from '../../ui/Sheet';

type Props = { feed: BotsFeed; host: string; folders: string[]; agent: AgentKind };

const MARK = 40;
const CATEGORIES: { id: TemplateCategory; text: string }[] = [
  { id: 'engineering', text: 'Engineering' },
  { id: 'ops', text: 'Ops' },
  { id: 'research', text: 'Research' },
  { id: 'personal', text: 'Personal' },
];
const EXAMPLES = ['Summarize new issues every morning', 'Check my docs for broken links each night'];

const styles = (t: Theme) =>
  StyleSheet.create({
    top: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 18, paddingBottom: 8 },
    who: { flex: 1, minWidth: 0, gap: 2 },
    title: { ...sans(24, 800, 26), ...tracking(24, TIGHT), color: t.text },
    sub: { ...mono(11, 400, 14), color: t.textFaint },
    describe: { flexDirection: 'row', alignItems: 'center', gap: 12, marginHorizontal: 18, marginTop: 8, padding: 14, borderRadius: 16, backgroundColor: mix(t.accent, 8), borderWidth: 1, borderColor: mix(t.accent, 40) },
    describeText: { flex: 1, minWidth: 0, gap: 2 },
    describeTitle: { ...sans(16, 700, 20), color: t.text },
    describeSub: { ...sans(13, 400, 18), color: t.textMuted },
    chips: { flexGrow: 0, paddingVertical: 12 },
    chipsContent: { gap: 8, paddingHorizontal: 18 },
    chip: { paddingVertical: 6, paddingHorizontal: 12, borderRadius: 14, backgroundColor: t.surface, borderWidth: 1, borderColor: t.border },
    chipOn: { backgroundColor: t.surfaceRaised, borderColor: t.borderStrong },
    chipText: { ...sans(14, 600, 18), color: t.textMuted },
    chipTextOn: { color: t.text },
    row: { flexDirection: 'row', alignItems: 'flex-start', gap: 12, paddingVertical: 14, paddingHorizontal: 18, borderTopWidth: 1, borderTopColor: t.border },
    rowText: { flex: 1, minWidth: 0, gap: 3 },
    rowName: { ...sans(17, 700, 21) },
    rowLine: { ...mono(11, 400, 14), color: t.textFaint },
    rowDesc: { ...sans(13, 400, 18), color: t.textMuted },
    install: { alignSelf: 'center', paddingVertical: 7, paddingHorizontal: 14, borderRadius: 10, backgroundColor: t.surfaceRaised, borderWidth: 1, borderColor: t.borderStrong },
    installText: { ...sans(14, 700, 18), color: t.text },
    empty: { ...sans(15, 400, 20), color: t.textMuted, paddingHorizontal: 18, paddingTop: 12 },
    state: { alignItems: 'flex-start', gap: 14, paddingHorizontal: 18, paddingTop: 24 },
    muted: { ...sans(14, 400, 18), color: t.textMuted },
    caps: { ...mono(11, 400, 14), ...tracking(11, CAPS), color: t.textFaint },
    folder: { flexDirection: 'row', alignItems: 'center', gap: 12, padding: 12, borderRadius: 14, backgroundColor: t.surface, borderWidth: 1, borderColor: t.border },
    folderOn: { borderColor: t.accent, backgroundColor: mix(t.accent, 8) },
    radio: { width: 18, height: 18, borderRadius: 9, borderWidth: 2, borderColor: t.borderStrong, alignItems: 'center', justifyContent: 'center' },
    radioOn: { borderColor: t.accent },
    radioDot: { width: 8, height: 8, borderRadius: 4, backgroundColor: t.accent },
    folderPath: { ...mono(13, 700, 18), flex: 1, minWidth: 0, color: t.text },
    note: { ...sans(13, 400, 18), color: t.textMuted },
    input: { ...mono(14, 400, 20), minHeight: 96, padding: 12, borderRadius: 14, backgroundColor: t.surface, borderWidth: 1, borderColor: t.border, color: t.text, textAlignVertical: 'top' },
    count: { ...mono(11, 400, 14), color: t.textFaint, textAlign: 'right' },
    example: { paddingVertical: 6, paddingHorizontal: 12, borderRadius: 14, borderWidth: 1, borderColor: t.borderStrong },
    exampleText: { ...sans(13, 600, 18), color: t.text },
    problem: { ...sans(14, 400, 18), color: t.lost },
    draftName: { ...sans(20, 700, 24), color: t.text },
    draftText: { ...mono(12, 400, 18), color: t.textMuted },
    notes: { gap: 6, padding: 12, borderRadius: 12, backgroundColor: mix(t.waiting, 6), borderWidth: 1, borderColor: mix(t.waiting, 40) },
  });

function Chip({ text, on, onPress }: { text: string; on: boolean; onPress: () => void }) {
  const s = useStyles(styles);
  return (
    <Press style={[s.chip, on && s.chipOn]} label={text} onPress={onPress}>
      <Text style={[s.chipText, on && s.chipTextOn]}>{text}</Text>
    </Press>
  );
}

function Folders({ folders, value, onPick }: { folders: string[]; value: string; onPick: (folder: string) => void }) {
  const s = useStyles(styles);
  return (
    <View style={{ gap: 8 }}>
      <Text style={s.caps}>PROJECT FOLDER</Text>
      {folders.length ? (
        folders.map(folder => (
          <Press key={folder} style={[s.folder, value === folder && s.folderOn]} label={folder} onPress={() => onPick(folder)}>
            <View style={[s.radio, value === folder && s.radioOn]}>{value === folder ? <View style={s.radioDot} /> : null}</View>
            <Text style={s.folderPath} numberOfLines={1}>
              {folder}
            </Text>
          </Press>
        ))
      ) : (
        <Text style={s.note}>Open an agent in a folder on your computer first, then install the template.</Text>
      )}
    </View>
  );
}

function InstallBody({ feed, host, template, folders, agent }: { feed: BotsFeed; host: string; template: Template; folders: string[]; agent: AgentKind }) {
  const s = useStyles(styles);
  const [folder, setFolder] = useState(folders[0] || '');
  const mark = { id: -1, avatarSeed: template.avatarSeed, avatarColor: template.avatarColor };
  return (
    <>
      <SheetScroll>
        <View style={s.row}>
          <Mascot bot={mark} mood="idle" size={MARK} />
          <View style={s.rowText}>
            <Text style={[s.rowName, { color: nameColor(mark) }]}>{template.name}</Text>
            <Text style={s.rowLine}>{templateLine(template)}</Text>
            <Text style={s.rowDesc}>{template.description}</Text>
          </View>
        </View>
        <Folders folders={folders} value={folder} onPick={setFolder} />
        <Text style={s.note}>{INSTALL_NOTE}</Text>
      </SheetScroll>
      <SheetFoot>
        <Button
          kind="primary"
          big
          text={`Install on ${host}`}
          onPress={() => {
            if (!folder) return;
            feed.install(template, folder, agent);
            closeSheet();
            feed.show('list');
          }}
        />
      </SheetFoot>
    </>
  );
}

function DescribeBody({ feed, folders, agent }: { feed: BotsFeed; folders: string[]; agent: AgentKind }) {
  const s = useStyles(styles);
  const { draft, drafting, draftProblem } = useStore(feed.store);
  const [sentence, setSentence] = useState('');
  const [folder, setFolder] = useState(folders[0] || '');
  if (draft) {
    return (
      <>
        <SheetScroll>
          <Text style={s.draftName}>{draft.draft.name}</Text>
          <Text style={s.draftText}>{`${draft.draft.agent} · ${draft.draft.folder}`}</Text>
          <Text style={s.draftText}>{draftLine(draft.draft)}</Text>
          <Text style={s.draftText} numberOfLines={6}>
            {draft.draft.instructions}
          </Text>
          {draft.notes.length ? (
            <View style={s.notes}>
              {draft.notes.map(note => (
                <Text key={note} style={s.note}>{`! ${note}`}</Text>
              ))}
            </View>
          ) : null}
          <Text style={s.note}>Saved turned off. You pick when to start it.</Text>
        </SheetScroll>
        <SheetFoot>
          <Button
            kind="primary"
            big
            text="Save bot"
            onPress={() => {
              feed.saveDraft();
              closeSheet();
              feed.show('list');
            }}
          />
        </SheetFoot>
      </>
    );
  }
  return (
    <>
      <SheetScroll>
        <TextInput style={s.input} multiline editable={!drafting} maxLength={MAX_SENTENCE} value={sentence} onChangeText={setSentence} placeholder="Describe what the bot should do, in one sentence" accessibilityLabel="Describe your bot" />
        <Text style={s.count}>{`${[...sentence].length} / ${MAX_SENTENCE}`}</Text>
        <View style={{ flexDirection: 'row', flexWrap: 'wrap', gap: 8 }}>
          {EXAMPLES.map(example => (
            <Press key={example} style={s.example} label={example} onPress={() => setSentence(example)}>
              <Text style={s.exampleText}>{example}</Text>
            </Press>
          ))}
        </View>
        <Folders folders={folders} value={folder} onPick={setFolder} />
        {draftProblem ? <Text style={s.problem}>Could not draft the bot. Nothing was created. Your description is kept.</Text> : null}
        <Text style={s.note}>{DESCRIBE_NOTE}</Text>
      </SheetScroll>
      <SheetFoot>
        <Button kind="primary" big text={drafting ? 'Drafting your bot…' : 'Draft it'} onPress={() => (canDescribe(sentence, folder, drafting) ? feed.describe(sentence, folder, agent) : undefined)} />
      </SheetFoot>
    </>
  );
}

export function openDescribe(feed: BotsFeed, folders: string[], agent: AgentKind): void {
  feed.clearDraft();
  openSheet({ title: 'Describe your bot', sub: 'Octo drafts it. You review it before anything is created.', tall: true, content: <DescribeBody feed={feed} folders={folders} agent={agent} /> });
}

function openInstall(feed: BotsFeed, host: string, template: Template, folders: string[], agent: AgentKind): void {
  openSheet({ title: 'Install template', sub: `Installs on ${host}`, tall: true, content: <InstallBody feed={feed} host={host} template={template} folders={folders} agent={agent} /> });
}

function TemplateRow({ template, onInstall }: { template: Template; onInstall: () => void }) {
  const s = useStyles(styles);
  const mark = { id: -1, avatarSeed: template.avatarSeed, avatarColor: template.avatarColor };
  return (
    <View style={s.row}>
      <Mascot bot={mark} mood="idle" size={MARK} />
      <View style={s.rowText}>
        <Text style={[s.rowName, { color: nameColor(mark) }]} numberOfLines={1}>
          {template.name}
        </Text>
        <Text style={s.rowLine}>{templateLine(template)}</Text>
        <Text style={s.rowDesc} numberOfLines={2}>
          {template.description}
        </Text>
      </View>
      <Press style={s.install} label={`Install ${template.name}`} onPress={onInstall}>
        <Text style={s.installText}>Install</Text>
      </Press>
    </View>
  );
}

export function Templates({ feed, host, folders, agent }: Props) {
  const s = useStyles(styles);
  const t = useTheme();
  const insets = useSafeAreaInsets();
  const { templates, status } = useStore(feed.store);
  const [category, setCategory] = useState<TemplateCategory | typeof ALL_TEMPLATES>(ALL_TEMPLATES);
  const shown = templates ? filterTemplates(templates, category) : [];
  return (
    <View style={{ flex: 1 }}>
      <View style={[s.top, { paddingTop: insets.top + 8 }]}>
        <Round icon="back" label="back" onPress={() => feed.back()} />
        <View style={s.who}>
          <Text style={s.title} numberOfLines={1}>
            Templates
          </Text>
          <Text style={s.sub} numberOfLines={1}>{`Installs on ${host}`}</Text>
        </View>
      </View>
      <ScrollView contentContainerStyle={{ paddingBottom: insets.bottom + 28 }} showsVerticalScrollIndicator={false}>
        <Press style={s.describe} label="Describe it" onPress={() => openDescribe(feed, folders, agent)}>
          <Icon name="plus" size={18} color={t.accent} />
          <View style={s.describeText}>
            <Text style={s.describeTitle}>Describe it</Text>
            <Text style={s.describeSub}>Say it in one sentence, get a draft.</Text>
          </View>
        </Press>
        {templates ? (
          <>
            <ScrollView horizontal showsHorizontalScrollIndicator={false} style={s.chips} contentContainerStyle={s.chipsContent}>
              <Chip text="All" on={category === ALL_TEMPLATES} onPress={() => setCategory(ALL_TEMPLATES)} />
              {CATEGORIES.map(entry => (
                <Chip key={entry.id} text={entry.text} on={category === entry.id} onPress={() => setCategory(entry.id)} />
              ))}
            </ScrollView>
            {shown.length ? shown.map(template => <TemplateRow key={template.id} template={template} onInstall={() => openInstall(feed, host, template, folders, agent)} />) : <Text style={s.empty}>No template in this category.</Text>}
          </>
        ) : status === 'error' ? (
          <View style={s.state}>
            <Note text="Could not read the templates from your computer" />
          </View>
        ) : (
          <View style={s.state}>
            <Text style={s.muted}>Reading the templates…</Text>
          </View>
        )}
      </ScrollView>
    </View>
  );
}

import { StyleSheet } from 'react-native';

import { title } from '../core/agents';
import { changeDevice, findDevice } from '../core/devices';
import type { ProfileSummary } from '../core/protocol';
import { useStore } from '../core/store';
import type { DeviceScope } from '../screens/device/context';
import { mix } from '../theme/color';
import { useStyles } from '../theme/styles';
import { useTheme } from '../theme/ThemeContext';
import type { Theme } from '../theme/tokens';
import { mono } from '../theme/type';
import { kindColor } from '../ui/atoms';
import { Icon } from '../ui/Icon';
import { Group, Option } from '../ui/Option';
import { ProviderMark } from '../ui/ProviderMark';
import { closeSheet, openSheet, SheetScroll } from '../ui/Sheet';

const OPTION_ICON = 18;

export function profileDetail(profile: ProfileSummary): string {
  const parts = [title(profile.agent)];
  if (profile.model) parts.push(profile.model);
  if (profile.effort) parts.push(profile.effort);
  return parts.join(' · ');
}

const styles = (_t: Theme) => StyleSheet.create({ mark: mono(15) });

function ProfilesBody({ scope }: { scope: DeviceScope }) {
  const { link, workspace } = scope;
  const t = useTheme();
  const s = useStyles(styles);
  const { overview } = useStore(link.store);
  const profiles = overview && overview.profiles ? overview.profiles : [];
  const current = workspace.currentProfile();
  const choose = (profile: ProfileSummary | null) => {
    const device = findDevice(scope.device.id);
    if (device) changeDevice(device.id, { prefs: { ...device.prefs, who: profile ? profile.agent : device.prefs.who, profile: profile ? profile.id : null } });
    closeSheet();
  };
  return (
    <SheetScroll>
      <Group>
        <Option
          icon={color => <Icon name="close" size={OPTION_ICON} color={color} />}
          text="No profile"
          detail="the agent, model and effort chosen here"
          tone={current ? undefined : 'current'}
          trail={current ? undefined : <Icon name="check" size={16} color={t.link} />}
          onPress={() => choose(null)}
        />
        {profiles.map(profile => (
          <Option
            key={profile.id}
            icon={() => <ProviderMark kind={profile.agent} size={OPTION_ICON} style={[s.mark, { color: kindColor(t, profile.agent) }]} />}
            iconFill={mix(kindColor(t, profile.agent), 14)}
            text={profile.name}
            detail={profileDetail(profile)}
            tone={current && current.id === profile.id ? 'current' : undefined}
            trail={current && current.id === profile.id ? <Icon name="check" size={16} color={t.link} /> : undefined}
            onPress={() => choose(profile)}
          />
        ))}
      </Group>
    </SheetScroll>
  );
}

export function openProfiles(scope: DeviceScope): void {
  openSheet({ title: 'Profile', sub: 'Opens the agent with its model, effort and instructions', content: <ProfilesBody scope={scope} /> });
}

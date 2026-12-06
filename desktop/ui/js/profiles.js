import { t } from './i18n.js';

export const MAX_PROFILES = 50;
export const MAX_PROFILE_NAME = 60;
export const MAX_PROFILE_INSTRUCTIONS = 8000;

const EFFORT_KINDS = ['claude', 'codex'];

export const profilesOf = (overview) => (overview && Array.isArray(overview.profiles) ? overview.profiles.filter(Boolean) : []);

export const takesEffort = (kind) => EFFORT_KINDS.includes(kind);

export const profileKinds = (kinds) => (Array.isArray(kinds) ? kinds.filter((kind) => kind !== 'terminal') : []);

export const profileHandle = (name) => name.trim().split(/\s+/).join('-').toLowerCase();

export const emptyForm = (agent) => ({ name: '', agent, model: '', effort: '', instructions: '' });

export const formOf = (profile) => ({
  name: profile.name,
  agent: profile.agent,
  model: profile.model || '',
  effort: profile.effort || '',
  instructions: profile.instructions || '',
});

export function draftOf(form) {
  return {
    name: form.name.trim(),
    agent: form.agent,
    model: form.model.trim() || null,
    effort: takesEffort(form.agent) ? form.effort.trim() || null : null,
    instructions: form.instructions.trim(),
  };
}

export function validateForm(form, profiles = [], editing = null) {
  const name = form.name.trim();
  if (!name) return { field: 'name', message: t('Give the profile a name') };
  if ([...name].length > MAX_PROFILE_NAME) return { field: 'name', message: t('A profile name can have up to {max} characters', { max: MAX_PROFILE_NAME }) };
  if (name.includes(',')) return { field: 'name', message: t('A profile name cannot have commas') };
  if (profiles.some((profile) => profile.id !== editing && profileHandle(profile.name) === profileHandle(name))) return { field: 'name', message: t('There is already a profile with that name') };
  if (editing === null && profiles.length >= MAX_PROFILES) return { field: 'name', message: t('Too many profiles; delete some first') };
  if (!form.agent) return { field: 'agent', message: t('Choose an agent') };
  if ([...form.instructions.trim()].length > MAX_PROFILE_INSTRUCTIONS) return { field: 'instructions', message: t('The instructions can have up to {max} characters', { max: MAX_PROFILE_INSTRUCTIONS }) };
  return null;
}

export const profileFor = (profiles, id, kind) => profiles.find((profile) => profile.id === id && profile.agent === kind) || null;

export const prefillOf = (profile) => ({ kind: profile.agent, model: profile.model || null, effort: takesEffort(profile.agent) ? profile.effort || null : null });

export function profileLine(profile) {
  const parts = [profile.model || t('Default model')];
  if (takesEffort(profile.agent)) parts.push(profile.effort || t('Default effort'));
  parts.push(profile.hasInstructions ? t('With instructions') : t('No instructions'));
  return parts.join(' · ');
}

export const saveProfileMessage = (form) => ({ type: 'saveProfile', profile: draftOf(form) });
export const updateProfileMessage = (id, form) => ({ type: 'updateProfile', id, profile: draftOf(form) });
export const deleteProfileMessage = (id) => ({ type: 'deleteProfile', id });
export const profileMessage = (id) => ({ type: 'profile', id });

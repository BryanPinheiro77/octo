import { askModelsOf } from './composer.js';
import { closeDialog, confirm, openDialog } from './dialogs.js';
import { $, h, svg } from './dom.js';
import { chosenModel, effortChoices, kindColor, label } from './format.js';
import { t } from './i18n.js';
import { ICON_PLUS } from './icons.js';
import {
  MAX_PROFILES, MAX_PROFILE_INSTRUCTIONS, MAX_PROFILE_NAME,
  deleteProfileMessage, emptyForm, formOf, profileKinds, profileLine, profileMessage, profilesOf, saveProfileMessage, takesEffort, updateProfileMessage, validateForm,
} from './profiles.js';
import { fieldToFocus } from './routines.js';
import { modelsOf, state } from './state.js';
import { send } from './transport.js';

let editWanted = null;
let editing = null;

export const profilesSignature = () => JSON.stringify([profilesOf(state.overview), state.overview ? state.overview.kinds : null]);

function field(caption, control, hint) {
  return h('label', { class: 'routine-field' }, h('span', { class: 'caps' }, caption), control, hint ? h('span', { class: 'setting-description' }, hint) : null);
}

function choices(form, key, items, current, caption) {
  const known = !current || items.some(([id]) => id === current);
  const options = known ? items : [...items, [current, current]];
  return h(
    'select',
    { class: 'field', 'data-field': key, 'aria-label': caption, onchange: (event) => { form[key] = event.target.value; } },
    ...options.map(([id, name]) => h('option', { value: id, selected: id === current }, name)),
  );
}

function modelControls(form) {
  const models = modelsOf(form.agent);
  const picked = chosenModel(models, form.model);
  const modelItems = [['', t('Default model')], ...models.map((model) => [model.id, model.name || model.id])];
  const effortItems = [['', t('Default effort')], ...effortChoices(models, picked).map((effort) => [effort.id, effort.name || effort.id])];
  return [
    field(t('Model'), choices(form, 'model', modelItems, form.model, t('Model'))),
    takesEffort(form.agent) ? field(t('Effort'), choices(form, 'effort', effortItems, form.effort, t('Effort'))) : null,
  ];
}

function openEditor(profile) {
  const profiles = profilesOf(state.overview);
  const kinds = profileKinds(state.overview && state.overview.kinds);
  const form = profile ? formOf(profile) : emptyForm(kinds[0] || '');
  const id = profile ? profile.id : null;
  const problem = h('p', { class: 'routine-problem', role: 'alert' });
  const draw = () => {
    askModelsOf(form.agent);
    const options = !form.agent || kinds.includes(form.agent) ? kinds : [form.agent, ...kinds];
    const agent = h(
      'select',
      {
        class: 'field',
        'data-field': 'agent',
        'aria-label': t('Agent'),
        onchange: (event) => {
          form.agent = event.target.value;
          form.model = '';
          form.effort = '';
          draw();
        },
      },
      ...options.map((kind) => h('option', { value: kind, selected: kind === form.agent }, label(kind))),
    );
    const name = h('input', {
      class: 'field', type: 'text', spellcheck: 'false', value: form.name, 'data-field': 'name', maxlength: String(MAX_PROFILE_NAME), placeholder: t('Reviewer'), oninput: (event) => { form.name = event.target.value; },
    });
    const instructions = h('textarea', {
      class: 'field routine-instruction', 'data-field': 'instructions', spellcheck: 'false', maxlength: String(MAX_PROFILE_INSTRUCTIONS), placeholder: t('What should every agent opened with this profile know or do first?'),
      oninput: (event) => { form.instructions = event.target.value; },
    }, form.instructions);
    const save = () => {
      const found = validateForm(form, profiles, id);
      problem.textContent = found ? found.message : '';
      if (found) {
        const control = fieldToFocus($('dialog'), found.field);
        if (control) control.focus();
        return;
      }
      send(profile ? updateProfileMessage(id, form) : saveProfileMessage(form));
      closeDialog();
    };
    editing = { form, draw };
    openDialog(
      profile ? t('Edit the profile {name}', { name: profile.name }) : t('New profile'),
      h(
        'div',
        { class: 'routine-form' },
        field(t('Name'), name, t('Type @name after /race to race it.')),
        field(t('Agent'), agent),
        ...modelControls(form),
        field(t('Instructions'), instructions, t('They come before the task you write when you open an agent with this profile.')),
        problem,
      ),
      [h('button', { class: 'button', type: 'button', onclick: closeDialog }, t('Cancel')), h('button', { class: 'button primary', type: 'button', onclick: save }, t('Save'))],
    );
    $('dialog').addEventListener('close', () => { if (editing && editing.form === form) editing = null; }, { once: true });
  };
  draw();
}

async function deleteProfile(profile) {
  const sure = await confirm({ title: t('Delete the profile {name}?', { name: profile.name }), text: t('The agents it already opened are not touched.'), action: t('Delete'), danger: true });
  if (sure) send(deleteProfileMessage(profile.id));
}

function askToEdit(profile) {
  editWanted = profile.id;
  send(profileMessage(profile.id));
}

export function onProfile(profile) {
  if (!profile || profile.id === undefined) return;
  if (editWanted !== profile.id) return;
  editWanted = null;
  openEditor(profile);
}

export function onModelsHeard(kind) {
  if (editing && editing.form.agent === kind && $('dialog').open) editing.draw();
}

function profileRow(profile) {
  return h(
    'div',
    { class: 'routine', 'data-profile': String(profile.id) },
    h(
      'div',
      { class: 'setting' },
      h(
        'div',
        { class: 'setting-text' },
        h('span', { class: 'setting-title' }, profile.name, ' ', h('span', { class: 'routine-agent', style: `color:${kindColor(profile.agent)}` }, label(profile.agent))),
        h('span', { class: 'setting-description' }, profileLine(profile)),
      ),
      h(
        'div',
        { class: 'setting-controls' },
        h('button', { class: 'link-button', type: 'button', onclick: () => askToEdit(profile) }, t('Edit')),
        h('button', { class: 'link-button', type: 'button', onclick: () => deleteProfile(profile) }, t('Delete')),
      ),
    ),
  );
}

export function profilesSection() {
  const profiles = profilesOf(state.overview);
  const kinds = profileKinds(state.overview && state.overview.kinds);
  const add = h(
    'button',
    { class: 'button primary routine-new', type: 'button', disabled: profiles.length >= MAX_PROFILES || !kinds.length, onclick: () => openEditor(null) },
    svg(ICON_PLUS),
    h('span', null, t('New profile')),
  );
  return h(
    'section',
    { class: 'settings-section' },
    h(
      'div',
      { class: 'settings-heading with-text' },
      h('h2', null, t('Profiles')),
      h('p', null, t('A profile saves an agent, a model, an effort and the instructions an agent starts with. Pick one next to the task box, or race profiles with /race @name @name.')),
    ),
    h('div', { class: 'routine-bar' }, add, h('span', { class: 'setting-description' }, t('{count} of {max} profiles', { count: profiles.length, max: MAX_PROFILES }))),
    profiles.length ? profiles.map(profileRow) : h('p', { class: 'routine-empty' }, t('No profiles yet.')),
  );
}

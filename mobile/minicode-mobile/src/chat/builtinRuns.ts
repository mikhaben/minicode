import { builtinRunsReader, effortLevelLabel, subagentModelName, type BuiltinRun } from '@minicode/core';
import type { HostModelCatalog } from '@minicode/protocol';
import { retained } from '../app/types';
import type { SessionState } from '../data/sessionStore';
import { effortLabel, effortSetting, modelNameWithoutHarness } from '../features/sessionOptions';


/** Core's `builtinRunsReader` over the session a load state retains. */
export function retainedRunsReader(): (state: SessionState) => readonly BuiltinRun[] {
  const read = builtinRunsReader();
  return state => read(retained(state));
}

/** A run's model as the catalog names it, without the harness the logo already shows; none when unspecified. */
export function runModelName(run: Pick<BuiltinRun, 'model'>, harness: string, catalog: HostModelCatalog | undefined): string | undefined {
  const name = subagentModelName(run.model, catalog?.models[harness] ?? []);
  return name && modelNameWithoutHarness(name, harness);
}

/**
 * The effort a run reports, in the composer's words for that level: any of the harness's models
 * that offers the level names it, since a run reports its resolved model while the catalog lists
 * aliases. None when the daemon can't tell.
 */
export function runEffortName(run: Pick<BuiltinRun, 'native'>, harness: string, catalog: HostModelCatalog | undefined): string | undefined {
  const level = run.native?.effort?.trim();
  if (!level) return undefined;
  const setting = (catalog?.models[harness] ?? []).map(effortSetting).find(item => item?.options.some(option => option.value === level));
  if (setting) return effortLabel(setting, { [setting.id]: level });
  return harness === 'codex' ? effortLevelLabel('reasoningEffort', level) : level;
}

import { renderHook } from '@testing-library/react-native';
import { host } from '@minicode/host';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { retryFailedProjectLogos, useProjectLogo } from './projectLogos';

afterEach(() => { jest.restoreAllMocks(); });

test('a logo revision that is not 16 lowercase hex digits is a failed logo, never read from the machine or used as a file name', async () => {
  const call = jest.spyOn(host, 'call');
  const { result } = await renderHook(() => useProjectLogo('demo', 'project-atlas', '../../escape'));
  expect(result.current).toEqual({ kind: 'failed', error: 'Project logo revision "../../escape" is not 16 lowercase hex digits, so it names no file.' });
  retryFailedProjectLogos('demo');
  expect(call).not.toHaveBeenCalled();
  expect(fakeFileSystem.operations()).toEqual([]);
});

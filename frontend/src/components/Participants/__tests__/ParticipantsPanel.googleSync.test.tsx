import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, render, screen } from '@testing-library/react';

const { invoke, handlers } = vi.hoisted(() => ({
  invoke: vi.fn(),
  handlers: new Map<string, () => void>(),
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
vi.mock('@/lib/safe-listen', () => ({
  safeListen: (name: string, handler: () => void) => {
    handlers.set(name, handler);
    return () => handlers.delete(name);
  },
}));

import { ParticipantsPanel } from '@/components/Participants/ParticipantsPanel';

beforeEach(() => {
  invoke.mockReset();
  handlers.clear();
});

describe('ParticipantsPanel — Google names and photos that arrive late', () => {
  it('shows the directory name on the open page once Google sync reports a change', async () => {
    let displayName = 'robin@example.com';
    invoke.mockImplementation(async (cmd: string) =>
      cmd === 'api_get_meeting_participants'
        ? [{ personId: 'p1', displayName, email: 'robin@example.com', role: null, source: 'calendar' }]
        : [],
    );
    render(<ParticipantsPanel meetingId="m1" />);
    await screen.findByText('robin@example.com');

    displayName = 'Robin Lee';
    act(() => handlers.get('google-calendar-synced')?.());

    expect(await screen.findByText('Robin Lee')).toBeInTheDocument();
  });
});

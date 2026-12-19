'use client';

/**
 * One row of the To-do tab (specs/0088), laid out in columns so each item takes a
 * single line where its title fits: grip · checkbox · title · Topic · Due · open/menu. The
 * column template comes from `todoGrid` so the list header lines up with the rows. The Topic
 * column (specs/0089) is there only when some row in the view is tagged, so untagged lists
 * keep their full title width; its chip opens the topic, and `@topic` in the inline edit
 * re-tags the item either way.
 *
 * Selection and editing are driven by the list (see `useTodoListKeys`): a click on the
 * row selects it, a click on the title of the selected row edits it in place (Enter
 * saves, Esc cancels, a trailing "(Friday)" becomes the due date). The chevron opens the
 * detail page. A highlight (⌘4 yellow / ⌘5 green) marks the title like a highlighter pen.
 *
 * `compact` (a half-width card, e.g. a topic's action items) drops the column grid for a
 * flex row: checkbox · title · actions, the title taking all the width between them. The
 * due date (and topic chip) sit on a line under the title only when there is one, so an
 * undated row stays one line; "Set due date…" in its menu opens the date picker.
 */

import { useEffect, useRef, useState, type ReactNode } from 'react';
import { CalendarDays, ChevronRight, EyeOff, Trash2, X } from '@/components/ui/icons';
import { Checkbox } from '@/components/ui/checkbox';
import { DeckIcon } from '@/components/ui/deck-icon';
import { IconButton } from '@/components/ui/icon-button';
import { MenuButton } from '@/components/ui/menu-button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import type { Highlight } from '@/hooks/useTodoListKeys';
import { parseTodoText, titleSegments } from '@/lib/todo-parse';
import { cn } from '@/lib/utils';
import type { ActionItem, ActionItemStatus } from '@/types';
import { TopicChip } from './TopicChip';
import { DueDateControl } from './DueDateControl';
import { MentionInput, type MentionTopic } from './MentionInput';

/**
 * checkbox · title · due · actions — shared by the header and every row. Every cell's
 * content starts at x=0 of its track (no inset padding), so the header labels sit exactly
 * over the text below, and every cell centres in a 20px band matching the title's first
 * line (`text-sm leading-5`), so a long title wraps downward without dragging the
 * checkbox or the date off its first line.
 */
export const todoGrid = (withTopic: boolean) =>
  withTopic
    ? 'grid grid-cols-[1rem_minmax(0,1fr)_8rem_7.5rem_3.5rem] items-start gap-x-3'
    : 'grid grid-cols-[1rem_minmax(0,1fr)_7.5rem_3.5rem] items-start gap-x-3';

/** `compact` rows: plain flex (no arbitrary grid template), checkbox · title · actions. */
const COMPACT_ROW = 'flex items-start gap-x-3';

/** Highlighter-pen washes on the title text. */
const HIGHLIGHT_CLASS: Record<Highlight, string> = {
  yellow: 'bg-highlight-yellow',
  green: 'bg-highlight-green',
};

export const todoRowDomId = (id: string) => `todo-row-${id}`;

interface TodoListRowProps {
  item: ActionItem;
  nameById: Map<string, string>;
  sourceCount?: number;
  adoptedFrom?: string | null;
  highlight?: Highlight | null;
  selected?: boolean;
  editing?: boolean;
  dragHandle?: ReactNode;
  onSelect: (item: ActionItem) => void;
  onStartEdit: (item: ActionItem) => void;
  /** Enter / blur in the edit field: the title with any trailing "(date)" split off. */
  onCommitEdit: (
    item: ActionItem,
    title: string,
    dueDate: string | null,
    /** The topic picked during this edit; undefined = not touched. */
    topic?: MentionTopic | null,
  ) => void;
  onCancelEdit: () => void;
  onOpen: (item: ActionItem) => void;
  onSetStatus: (item: ActionItem, status: ActionItemStatus) => void | Promise<void>;
  onSetDueDate: (item: ActionItem, dueDate: string | null) => void | Promise<void>;
  onDelete: (item: ActionItem) => void | Promise<void>;
  onToggleHighlight: (item: ActionItem, color: Highlight) => void;
  /** Omitted where the list can't be reordered (`TodoList` without `reorder`). */
  onMoveToTop?: (item: ActionItem) => void;
  /** A ticked-off row's ✕: take it off this list (a topic's dismiss, specs/0089). */
  onDismissDone?: (item: ActionItem) => void;
  /** Open topics for the `@` picker (specs/0089). */
  topics?: MentionTopic[];
  onOpenTopic?: (topicId: string) => void;
  /** Render the Topic column; the list passes whether any row in the view is tagged. */
  showTopic?: boolean;
  /** Two-line layout for narrow containers (see the file comment). */
  compact?: boolean;
}

export function TodoListRow({
  item,
  nameById,
  sourceCount,
  adoptedFrom = null,
  highlight = null,
  selected = false,
  editing = false,
  dragHandle,
  onSelect,
  onStartEdit,
  onCommitEdit,
  onCancelEdit,
  onOpen,
  onSetStatus,
  onSetDueDate,
  onDelete,
  onToggleHighlight,
  onMoveToTop,
  onDismissDone,
  topics,
  onOpenTopic,
  showTopic = true,
  compact = false,
}: TodoListRowProps) {
  const [pickedTopic, setPickedTopic] = useState<MentionTopic | null | undefined>(undefined);
  // "Set due date…" in the row menu opens the date picker; on a compact undated row this
  // also brings up the date line so the picker has an anchor.
  const [dueOpen, setDueOpen] = useState(false);
  const openingDue = useRef(false);
  const hasDue = Boolean(item.dueDate || item.dueHint?.trim());
  const completed = item.status === 'completed';
  const meta = [
    sourceCount !== undefined && sourceCount > 1 ? `from ${sourceCount} Meetings` : null,
    adoptedFrom ? `adopted from ${adoptedFrom}` : null,
  ].filter(Boolean);

  const commit = (serialized: string) => {
    const { title, dueDate } = parseTodoText(serialized.trim(), new Date());
    onCommitEdit(item, title, dueDate, pickedTopic);
  };
  useEffect(() => {
    if (!editing) setPickedTopic(undefined);
  }, [editing]);
  const topicId = pickedTopic === undefined ? (item.topicId ?? null) : (pickedTopic?.id ?? null);

  const topicCell = showTopic ? (
    <span className="flex h-5 min-w-0 items-center">
      {item.topicId && item.topicName && (
        <TopicChip name={item.topicName} onClick={() => onOpenTopic?.(item.topicId!)} className="-ml-1" />
      )}
    </span>
  ) : null;
  // Compact: the date sizes to its label (a percentage max-width under the shrink-to-fit
  // second line collapsed it to "To…").
  const dueCell = (
    <span className={cn('flex h-5 items-center', !compact && 'min-w-0')}>
      {/* -ml-1 cancels the control's hover padding so the date sits under the header. */}
      <DueDateControl
        item={item}
        onSetDueDate={onSetDueDate}
        quietWhenEmpty
        className={cn('-ml-1', !compact && 'max-w-full')}
        open={dueOpen}
        onOpenChange={setDueOpen}
      />
    </span>
  );
  const actionsCell = (
    <span className="flex h-5 items-center justify-end gap-0.5">
      {completed && onDismissDone ? (
        <IconButton
          variant="ghost"
          size="sm"
          label={`Dismiss "${item.description}" from this Topic`}
          icon={<DeckIcon icon={X} size={14} />}
          onClick={(e) => {
            e.stopPropagation();
            onDismissDone(item);
          }}
        />
      ) : (
      <IconButton
        variant="ghost"
        size="sm"
        label="Open details"
        icon={<DeckIcon icon={ChevronRight} size={14} />}
        onClick={(e) => {
          e.stopPropagation();
          onOpen(item);
        }}
        className={cn(
          'opacity-0 transition-opacity focus-visible:opacity-100 group-hover:opacity-100',
          selected && 'opacity-100',
        )}
      />
      )}
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <MenuButton
            label={`Options for "${item.description}"`}
            className="opacity-0 transition-opacity focus-visible:opacity-100 group-hover:opacity-100 data-[state=open]:opacity-100"
          />
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="end"
          onClick={(e) => e.stopPropagation()}
          // Handing focus back to the ⋯ key would count as a focus-outside and shut the
          // date picker this menu just opened.
          onCloseAutoFocus={(e) => {
            if (openingDue.current) {
              e.preventDefault();
              openingDue.current = false;
            }
          }}
        >
          {onMoveToTop && (
            <DropdownMenuItem onSelect={() => onMoveToTop(item)}>
              Move to top <DropdownMenuShortcut>⌘1</DropdownMenuShortcut>
            </DropdownMenuItem>
          )}
          <DropdownMenuItem
            icon={CalendarDays}
            onSelect={() => {
              openingDue.current = true;
              setDueOpen(true);
            }}
          >
            {hasDue ? 'Change due date…' : 'Set due date…'}
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => onToggleHighlight(item, 'yellow')}>
            {highlight === 'yellow' ? 'Remove highlight' : 'Highlight yellow'}
            <DropdownMenuShortcut>⌘4</DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => onToggleHighlight(item, 'green')}>
            {highlight === 'green' ? 'Remove highlight' : 'Highlight green'}
            <DropdownMenuShortcut>⌘5</DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          {item.source === 'manual' ? (
            <DropdownMenuItem icon={Trash2} variant="destructive" onSelect={() => void onDelete(item)}>
              Delete
            </DropdownMenuItem>
          ) : (
            <DropdownMenuItem icon={EyeOff} onSelect={() => void onSetStatus(item, 'dismissed')}>
              Dismiss
            </DropdownMenuItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
    </span>
  );

  return (
    <div
      id={todoRowDomId(item.id)}
      role="option"
      aria-selected={selected}
      // While editing, a click inside the field only moves the cursor: re-selecting the row
      // would focus the list, blur the field and end the edit.
      onClick={() => {
        if (!editing) onSelect(item);
      }}
      className={cn(
        compact ? COMPACT_ROW : todoGrid(showTopic),
        'group relative rounded-lg px-2 py-1 transition-colors',
        selected
          ? 'bg-accent ring-1 ring-inset ring-rule group-focus/list:ring-brand-edge'
          : 'hover:bg-accent/60',
      )}
    >
      {dragHandle && <span className="absolute -left-4 top-1 flex h-5 items-center">{dragHandle}</span>}
      <span className="flex h-5 shrink-0 items-center">
        <Checkbox
          checked={completed}
          aria-label={
            completed ? `Mark "${item.description}" as open` : `Mark "${item.description}" as completed`
          }
          onCheckedChange={(next) => void onSetStatus(item, next ? 'completed' : 'open')}
        />
      </span>

      <div className={cn('min-w-0 text-sm leading-5', compact && 'flex-1')}>
        {editing ? (
          <MentionInput
            value={item.description}
            onSubmit={commit}
            onCancel={onCancelEdit}
            submitOnBlur
            multiline
            autoFocus
            variant="bare"
            topics={topics}
            topicId={topicId}
            onTopicChange={setPickedTopic}
            ariaLabel="Edit To-Do"
            className="-mx-1 -my-0.5 leading-5"
          />
        ) : (
          <>
            <button // ui-gate: allow title text; it wraps across lines, which Button's nowrap fixed-height chrome can't
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                if (selected) onStartEdit(item);
                else onSelect(item);
              }}
              title={selected ? 'Click to edit' : undefined}
              className={cn(
                'cursor-text rounded-sm text-left text-foreground focus:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                completed && 'text-muted-foreground line-through',
              )}
            >
              <span
                className={cn(
                  highlight && ['-mx-1 rounded-sm px-1 py-0.5 box-decoration-clone', HIGHLIGHT_CLASS[highlight]],
                )}
              >
                {titleSegments(item.description, nameById).map((seg, i) =>
                  seg.kind === 'person' ? (
                    <span key={i} className="font-medium">
                      @{seg.name}
                    </span>
                  ) : (
                    <span key={i}>{seg.text}</span>
                  ),
                )}
              </span>
            </button>
            {meta.length > 0 && (
              <span className="ml-2 text-caption text-muted-foreground">{meta.join(' · ')}</span>
            )}
          </>
        )}
        {compact && (hasDue || dueOpen || (showTopic && item.topicId)) ? (
          <div className="flex min-w-0 items-center gap-2">
            {topicCell}
            {hasDue || dueOpen ? dueCell : null}
          </div>
        ) : null}
      </div>

      {compact ? null : (
        <>
          {topicCell}
          {dueCell}
        </>
      )}
      {compact ? <span className="shrink-0">{actionsCell}</span> : actionsCell}
    </div>
  );
}

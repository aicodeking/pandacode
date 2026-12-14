// One artboard (?device=&project= or &session=, &name=): the computer's rendered preview, which
// pinches to zoom on iOS (Android has a 1×/2×/3× zoom button and scrolls inside the preview), with the comments pinned on it; a tap drops a new pin and opens a field
// for the comment (design.comment). Below, the artboard's comments, open first, each with Resolve
// or Reopen (design.resolve); tapping a pin selects its row. Pins carry desktop Design's numbers and
// sit where its pins do; like desktop, only open comments draw a pin (a resolved one leaves the preview but keeps its
// row and number). Each row names its target as desktop does (the hit-map element, else the element kind), never a
// selector or coordinates. Pins follow the element a comment names on the current hit map; one whose element is gone
// keeps its stored spot, marked "Anchor not verified on phone". The hit map's own id and class fields match a pin's selector (its
// label only on an older host), so an #id pin follows its verified target while the hit map has that id. When the host pages
// comments, Load more fetches the next page, and a thread the host cut shows "N earlier replies". A reply or a resolve
// rebuilds the loaded window in the refreshed order with a fresh cursor, keeping the written thread only while verified
// at the refreshed revision, fetched earlier replies only while their revision is unchanged, and the scroll. Replies and the agent's note read as messages, and resolved comments (muted, labelled
// Resolved) can be hidden per board. The Reply action opens a box after the comment's note and replies, with Cancel
// (design.reply, Control/Full; an older desktop gets the update hint). A theme and width switch re-renders the preview
// on the computer; pins show, and drop, only at the board's own width and theme, with a one-tap way back. The desktop's
// Design view and the agent see the same comments.
import { Image } from 'expo-image';
import { Stack, useLocalSearchParams } from 'expo-router';
import { useHeaderHeight } from 'expo-router/react-navigation';
import { type ComponentRef, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AccessibilityInfo, ActivityIndicator, Alert, Modal, Platform, Pressable, type AccessibilityActionEvent, type NativeScrollEvent, type NativeSyntheticEvent, RefreshControl, ScrollView, StyleSheet, Text, TextInput, useWindowDimensions, View } from 'react-native';
import type { KeyboardAwareScrollViewRef } from 'react-native-keyboard-controller';
import { SafeAreaView } from 'react-native-safe-area-context';
import { useHostAllows, useHostSupports } from '../connect/api/capabilities.ts';
import { AccessNote } from '../ui/AccessNote.tsx';
import { addComment, commentLimit, COMMENTS_CHANGED_DURING_DOWNLOAD, hasPinRevision, isPinRevisionConflict, listComments, listReplies, MAX_COMMENT_BYTES, mergeCommentPages, previewArtboard, replyLimit, replyToComment, samePreviewRevision, setCommentStatus, type DesignComment, type DesignComments, type DesignPreview, type PinRevision, type PreviewElement } from '../connect/api/design.ts';
import { outdated } from '../connect/rpc.ts';
import { Banner, Button, Card, EmptyState, geometry, haptic, InnerCard, Row, Segmented, Toggle, type } from '../ui/ds/index.ts';
import { artboardTitle, commentLabel, commentSubtitle, draftWhere, groupPins, MOVED_SINCE_COMMENT, UNVERIFIED_ANCHOR, pinGroupLabel, pinnedComments, pinPoint, pinScrollOffset, relativeTime, resolvedHidden, setResolvedHidden, tapToArtboard, threadOrder, type Point, type PreviewSize } from '../ui/design/geometry.ts';
import { CommentRow } from '../ui/design/CommentRow.tsx';
import { useNow } from '../ui/design/now.ts';
import { pinLook, type PinKind } from '../ui/design/pins.ts';
import { ReplyBox } from '../ui/design/ReplyBox.tsx';
import { hasReplyDraft, isOutdatedError, REPLY_DISCARD_MESSAGE, REPLY_UPDATE_HINT, replyCancelAction, type ReplyDraft, replyMode, showWidthPinHint, updateReplyDraft, WIDTH_PIN_HINT } from '../ui/design/reply.ts';
import { androidPreviewHeight, commentTarget, draftTarget, earlierReplies, ELEMENT_PIN_PAGE_SIZE, elementPinPage, elementPinTargets, friendlyTarget, liveAnchor, nextZoom, previewAspect, rememberAspect, rememberedAspect, replyAuthor } from '../ui/design/target.ts';
import { rebuildCommentWindow, threadsAfterWrite, verifiedCommentWindow } from '../ui/design/window.ts';
import { CardTitled, glyph, Loading, styles as hub, useComputerName, useLoad } from '../ui/hub/common.tsx';
import { hasGlass } from '../ui/Glass.tsx';
import { HeaderActions } from '../ui/HeaderActions.tsx';
import { PUSHED_HEADER, PushedScroll, usePushedScroll } from '../ui/PushedScroll.tsx';
import { useColors } from '../ui/theme.ts';
import { DISCARD_TITLE, useDiscardGuard } from '../ui/useDiscardGuard.ts';

const DESIGN_ICON = glyph({ ios: 'paintbrush.pointed', android: 'brush' });
const PIN_SIZE = 22;
/** The smallest tap target, in points, a pin's hit area grows to. */
const PIN_TARGET = 44;
/** A selected pin grows and takes the accent ring so it stands out from its neighbours. */
const SELECTED_PIN_SIZE = 32;
const SELECTED_PIN_BORDER = 3;
const MAX_ZOOM = 4;
const PINCH_ZOOM = Platform.OS === 'ios';
/** The field's cap in UTF-16 units: a text within the byte limit never has more units than bytes. */
const MAX_COMMENT = MAX_COMMENT_BYTES;
/** VoiceOver and TalkBack choose a hit-map element, with a centre pin available when no target fits. */
const PIN_CENTER_ACTION = 'pinCenter';
const PIN_CENTER_LABEL = 'Pin comment at center';
const PICK_ELEMENT_ACTION = 'pickElement';
const PICK_ELEMENT_LABEL = 'Choose element to comment on';
/** The theme and width switches while a render loads: dimmed like a disabled button, and they take no taps. */
const BUSY_OPACITY = 0.45;
const PIN_ACTIONS = [{ name: 'activate', label: PICK_ELEMENT_LABEL }, { name: PICK_ELEMENT_ACTION, label: PICK_ELEMENT_LABEL }, { name: PIN_CENTER_ACTION, label: PIN_CENTER_LABEL }];

/** Preview overrides sent with design.preview: the board's own settings, or a theme and a width preset. */
type ThemeChoice = 'board' | 'light' | 'dark';
type WidthChoice = 'board' | '390' | '768' | '1280';
const THEME_OPTIONS = [{ value: 'board', label: 'Board' }, { value: 'light', label: 'Light' }, { value: 'dark', label: 'Dark' }] as const;
const WIDTH_OPTIONS = [{ value: 'board', label: 'Board' }, { value: '390', label: '390' }, { value: '768', label: '768' }, { value: '1280', label: '1280' }] as const;
const previewOptions = (theme: ThemeChoice, width: WidthChoice) => ({
  ...(theme !== 'board' ? { theme } : {}),
  ...(width !== 'board' ? { width: Number(width) } : {}),
});

type Draft = { at: Point; expected: PinRevision; target?: PreviewElement; staleAnchor?: boolean; rejectedPreview?: DesignPreview };
type PinOverrideReset = 'theme' | 'width' | 'both';

function pinOverrideNotice({ ownTheme, ownWidth, widthPinHint, themePinHint }: {
  ownTheme: boolean; ownWidth: boolean; widthPinHint: boolean; themePinHint: boolean;
}): { text: string; action?: { label: string; hint: string; reset: PinOverrideReset } } | null {
  if (ownTheme && ownWidth) return null;
  if (!ownTheme && !ownWidth) {
    return {
      text: widthPinHint && themePinHint
        ? 'Pins show in the board’s own theme and width. Switch Theme and Width to Board to place a pin.'
        : 'Pins show in the board’s own theme and width.',
      ...(widthPinHint && themePinHint ? {
        action: {
          label: 'Use Board theme and width',
          hint: 'Switches the preview back to the board’s own theme and width',
          reset: 'both',
        },
      } : {}),
    };
  }
  if (!ownTheme) {
    return {
      text: themePinHint ? 'Pins show in the board’s own theme. Switch Theme to Board to place a pin.' : 'Pins show in the board’s own theme.',
      ...(themePinHint ? {
        action: {
          label: 'Use Board theme',
          hint: 'Switches the preview back to the board’s own theme',
          reset: 'theme',
        },
      } : {}),
    };
  }
  return {
    text: widthPinHint ? `Pins show at the board’s own width. ${WIDTH_PIN_HINT}` : 'Pins show at the board’s own width.',
    ...(widthPinHint ? {
      action: {
        label: 'Use Board width',
        hint: 'Switches the preview back to the board’s own width',
        reset: 'width',
      },
    } : {}),
  };
}

const pinSize = (selected?: boolean) => (selected ? SELECTED_PIN_SIZE : PIN_SIZE);

/** A numbered disc on the preview. With `onPress` it is a button (its hit area grown to PIN_TARGET); without, taps pass through. */
function Pin({ at, number, kind, zoom, selected, stale, unverified, label, grouped, onPress }: { at: Point; number: number | string; kind: PinKind; zoom: number; selected?: boolean; stale?: boolean; unverified?: boolean; label?: string; grouped?: boolean; onPress?: () => void }) {
  const colors = useColors();
  const size = pinSize(selected);
  const tone = pinLook(colors, kind, selected);
  const frame = { left: at.x - size / 2, top: at.y - size / 2, width: size, height: size, borderRadius: size / 2 };
  const layer = kind === 'draft' ? 4 : (kind === 'open' ? 2 : 0) + Number(!!selected);
  // Native pinch scales the whole preview. Counter-scale the disc and its hit area together.
  const look = [styles.pin, frame, grouped && styles.clusterPin, selected && styles.selectedPin, stale && styles.stalePin,
    { transform: [{ scale: 1 / zoom }], zIndex: layer, elevation: selected && kind !== 'resolved' ? 4 : 0, backgroundColor: tone.fill, borderColor: tone.ring, shadowColor: colors.tint }];
  const digits = <Text numberOfLines={1} adjustsFontSizeToFit style={[type.caption, styles.pinText, { color: tone.text }]}>{grouped ? `${number}+` : number}</Text>;
  if (!onPress) return <View pointerEvents="none" style={look}>{digits}</View>;
  return (
    <Pressable onPress={onPress} hitSlop={Math.max(0, (PIN_TARGET - size) / 2)} style={look}
      accessibilityRole="button" accessibilityLabel={stale ? `${label}, ${unverified ? UNVERIFIED_ANCHOR : MOVED_SINCE_COMMENT}` : label} accessibilityState={{ selected: !!selected }} accessibilityHint={grouped ? 'Opens a list of comments at this spot' : 'Shows this comment in the list'}>
      {digits}
    </Pressable>
  );
}

/** A reply or the agent's note as a message: who wrote it and when, then the text with its line breaks. */
function Message({ author, at, text }: { author: string; at?: number; text: string }) {
  const colors = useColors();
  // Ticks once a minute so "2 min ago" keeps moving while the screen stays open.
  const now = useNow();
  const when = at !== undefined ? relativeTime(at, now) : '';
  return (
    <View style={styles.message} accessible accessibilityLabel={`${author}${when ? `, ${when}` : ''}: ${text}`}>
      <Text style={[type.caption, { color: colors.muted }]}>
        <Text style={styles.replyAuthor}>{author}</Text>{when ? ` · ${when}` : ''}
      </Text>
      <Text style={[type.body, { color: colors.text }]}>{text}</Text>
    </View>
  );
}

export default function DesignScreen() {
  const params = useLocalSearchParams<{ device: string; project?: string; session?: string; name: string; boardError?: string }>();
  const device = params.device ?? '';
  const name = params.name ?? '';
  const boardError = params.boardError?.trim();
  const t = { projectId: params.project || undefined, sessionId: params.session || undefined };
  const scroll = usePushedScroll();
  const headerHeight = useHeaderHeight();
  // Stay still until the OS answers, and follow changes while the screen remains open.
  const [reduceMotion, setReduceMotion] = useState(true);
  useEffect(() => {
    let active = true;
    let changed = false;
    const subscription = AccessibilityInfo.addEventListener('reduceMotionChanged', value => {
      changed = true;
      setReduceMotion(value);
    });
    void AccessibilityInfo.isReduceMotionEnabled().then(value => {
      if (active && !changed) setReduceMotion(value);
    }).catch(() => {});
    return () => { active = false; subscription.remove(); };
  }, []);
  const colors = useColors();
  const { width, height: windowHeight } = useWindowDimensions();
  // The preview's shown width: measured, with the screen's margins as the first guess.
  const [measured, setMeasured] = useState(0);
  const shownWidth = measured || width - geometry.screenMargin * 4;
  const computer = useComputerName(device);
  const supported = useHostSupports(device, 'design.comments');
  const canComment = useHostAllows(device, 'design.comment');
  const canResolve = useHostAllows(device, 'design.resolve');
  const replyAllowed = useHostAllows(device, 'design.reply');
  const replyServed = useHostSupports(device, 'design.reply');
  const key = `${device}/${t.projectId}/${t.sessionId}/${name}`;
  const aspectScope = { device, ...t };

  // Theme and width overrides re-request the preview under their own key; the host's render cache and rate limit still apply.
  const [themeChoice, setThemeChoice] = useState<ThemeChoice>('board');
  const [widthChoice, setWidthChoice] = useState<WidthChoice>('board');
  const keyAndView = `${key}/${themeChoice}/${widthChoice}`;
  // Body coordinates belong to the board's saved layout, so pins require its own width and theme.
  const ownWidth = widthChoice === 'board';
  const ownTheme = themeChoice === 'board';
  const aspectBoard = ownWidth ? name : `${name}@${widthChoice}`;
  const [hideResolved, setHideResolved] = useState(() => resolvedHidden(key));
  const loadPreview = useCallback(() => previewArtboard(device, t, name, previewOptions(themeChoice, widthChoice)), [keyAndView]); // eslint-disable-line react-hooks/exhaustive-deps
  const commentLoad = useRef(0);
  const loadComments = useCallback(() => {
    ++commentLoad.current;
    return listComments(device, t, name);
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  const preview = useLoad(supported ? loadPreview : null, keyAndView);
  const comments = useLoad(supported ? loadComments : null, key);
  const [pixels, setPixels] = useState<{ uri: string; width: number; height: number } | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState('');
  const [statusError, setStatusError] = useState('');
  const [selection, setSelection] = useState<{ id: string; replying?: boolean } | null>(null);
  const selected = selection?.id ?? null;
  const [pinPicker, setPinPicker] = useState<string | null>(null);
  const [elementPicker, setElementPicker] = useState<string | null>(null);
  const [elementQuery, setElementQuery] = useState('');
  const [elementLimit, setElementLimit] = useState(ELEMENT_PIN_PAGE_SIZE);
  const [replyDrafts, setReplyDrafts] = useState(() => new Map<string, ReplyDraft>());
  // The host answered design.reply with the update note: an older desktop, so the box gives way to the hint.
  const [replyOutdated, setReplyOutdated] = useState(false);
  // Continuations belong to one first page, including when useLoad refreshes it on reconnect.
  const [extraPages, setExtraPages] = useState<{ snapshot: DesignComments; page: DesignComments }>();
  const [earlierPages, setEarlierPages] = useState<{ snapshot: DesignComments; threads: Map<string, DesignComment> }>();
  // A write's refresh fetches the first page itself, so the loaded window can stay on it: `page` stands in for useLoad's
  // first page `under` until a reload replaces that (a reconnect, a pull to refresh or another board).
  const [refreshed, setRefreshed] = useState<{ under: DesignComments; page: DesignComments }>();
  const [moreError, setMoreError] = useState('');
  const [refreshing, setRefreshing] = useState(false);
  // Android's zoom step (1×, 2×, 3×) where the preview can't pinch.
  const [stepZoom, setStepZoom] = useState(1);
  const pageScroll = useRef<KeyboardAwareScrollViewRef>(null);
  const previewScroll = useRef<ComponentRef<typeof ScrollView>>(null);
  const horizontalPreviewScroll = useRef<ComponentRef<typeof ScrollView>>(null);
  const replyInput = useRef<ComponentRef<typeof TextInput>>(null);
  // The comment list on the page, and each row in it, so a tapped pin can scroll its row into view.
  const listTop = useRef(0);
  const listRef = useRef<ComponentRef<typeof View>>(null);
  const rowRefs = useRef(new Map<string, ComponentRef<typeof View>>());
  const previewTop = useRef(0);
  const [pinch, setPinch] = useState({ view: keyAndView, scale: 1 });
  // A new preview view remounts the native scroll view at 1×.
  if (pinch.view !== keyAndView) setPinch({ view: keyAndView, scale: 1 });
  const pinchZoom = pinch.scale;
  const trackPinch = PINCH_ZOOM ? (e: NativeSyntheticEvent<NativeScrollEvent>) => {
    const scale = e.nativeEvent.zoomScale || 1;
    setPinch(previous => previous.scale === scale ? previous : { ...previous, scale });
  } : undefined;
  const saving = busy === 'new';
  const release = useDiscardGuard(!!draft && !!text.trim(), { message: 'Your comment isn’t posted.' });
  // An unsent reply asks too, unless the comment's own guard already does.
  useDiscardGuard(hasReplyDraft(replyDrafts) && !(draft && text.trim()), { message: 'Your replies aren’t posted.' });

  const activePreview = preview.value;
  const pinPreview = hasPinRevision(activePreview) ? activePreview : undefined;
  const refreshError = preview.error ?? comments.error;
  const showRefreshError = (!!activePreview && preview.error !== undefined) || (!!comments.value && comments.error !== undefined);
  // The first page the loaded window stands on: useLoad's, or the one a write's refresh fetched to keep that window.
  const commentSnapshot = comments.value && refreshed?.under === comments.value ? refreshed.page : comments.value;
  const checking = preview.loading || comments.loading;
  const archived = preview.value?.archived === true || commentSnapshot?.archived === true;
  const { checkout, commentsModified } = commentSnapshot ?? {};
  const checkoutMismatch = !!activePreview?.checkoutId && !!checkout && activePreview.checkoutId !== checkout;
  const commentsCorrupt = commentSnapshot?.corrupt === true;
  const commentsTruncated = commentSnapshot?.hasMore === undefined && commentSnapshot?.truncated === true;
  const currentPreview = !!activePreview && !checking && refreshError === undefined && !commentsCorrupt && !checkoutMismatch && !refreshing;
  const currentComments = !!comments.value && !commentsCorrupt && !checking
    && comments.error === undefined && !statusError && !checkoutMismatch && !refreshing;
  // A successful load returns a new preview even if its checkout and revision are unchanged.
  const canPin = canComment && ownWidth && ownTheme && currentPreview && !!pinPreview && activePreview !== draft?.rejectedPreview && !archived;
  const canToggle = canResolve && currentComments && !!checkout && !archived;
  const updateForPin = canComment && currentPreview && !pinPreview && !archived;
  const updateForStatus = canResolve && currentComments && !checkout && !archived;
  const staleAnchor = draft?.staleAnchor === true;
  // Each row can offer Reply before it is selected.
  const replyShown = replyMode({ selected: true, archived, served: replyServed && !replyOutdated, allowed: replyAllowed, canResolve });
  const canSendReply = replyShown === 'open' && currentComments && !!checkout && !busy;
  const replyRevisionMissing = commentsModified === undefined;
  const widthPinHint = showWidthPinHint({ ownWidth, canComment, archived });
  const themePinHint = !ownTheme && canComment && !archived;
  // Keep the anchor stale until the user places it again, even if a later refresh restores the old revision.
  if (draft && activePreview && !staleAnchor && !samePreviewRevision(draft.expected, activePreview)) {
    setDraft({ ...draft, staleAnchor: true });
  }
  const size: PreviewSize | null = activePreview && pixels?.uri === activePreview.uri
    ? { width: pixels.width, height: pixels.height, scale: activePreview.scale }
    : null;
  // Reserve the final shape before the image loads: the host's reported size, else the last shape drawn for this board.
  const loadedPixels = activePreview && pixels?.uri === activePreview.uri ? pixels : null;
  const shownHeight = previewAspect(loadedPixels, activePreview, rememberedAspect(aspectScope, aspectBoard)) * shownWidth;
  // The drawn size: the shown one, times Android's zoom step.
  const zoom = PINCH_ZOOM ? 1 : stepZoom;
  const drawnWidth = shownWidth * zoom;
  const drawnHeight = shownHeight * zoom;
  const viewportHeight = PINCH_ZOOM ? shownHeight : androidPreviewHeight(shownHeight, windowHeight);
  const draftPin = draft && !checkoutMismatch && !refreshing && size && !staleAnchor ? pinPoint({ ...draft.at, width: 0, height: 0 }, size, drawnWidth, SELECTED_PIN_SIZE / 2 / pinchZoom) : null;
  const extraPage = extraPages?.snapshot === commentSnapshot ? extraPages?.page : undefined;
  const earlierThreads = earlierPages?.snapshot === commentSnapshot ? earlierPages?.threads : undefined;
  const loadedComments = commentSnapshot ? mergeCommentPages([commentSnapshot.comments, extraPage?.comments ?? []]) : [];
  const allThread = threadOrder(loadedComments, name);
  const listingPage = extraPage ?? commentSnapshot;
  const moreAfter = listingPage?.hasMore ? listingPage.nextAfterIndex : undefined;
  const resolvedCount = allThread.filter(c => c.status === 'resolved').length;
  const thread = hideResolved ? allThread.filter(c => c.status === 'open') : allThread;
  const showPins = ownWidth && ownTheme && !checkoutMismatch && !refreshing && !!size;
  // Only the board's saved width and theme describe the layout where its comments were placed.
  const targetElements = ownWidth && ownTheme ? activePreview?.elements : undefined;
  const allElementTargets = useMemo(() => elementPinTargets(targetElements), [targetElements]);
  const elementPage = elementPinPage(allElementTargets, elementQuery, elementLimit);
  const elementTargets = elementPage.targets;
  useEffect(() => {
    if (elementPicker !== keyAndView || !canPin || saving) return;
    // Let typing settle before speaking the updated result count.
    const timer = setTimeout(() => AccessibilityInfo.announceForAccessibility(elementPage.summary), 300);
    return () => clearTimeout(timer);
  }, [elementPicker, keyAndView, canPin, saving, elementQuery, elementPage.summary]);
  const closeElementPicker = () => setElementPicker(null);
  // The same verified target names the row and positions its pin; unresolved anchors keep their saved coordinates.
  const anchors = new Map(allThread.map(c => [c.id, liveAnchor(c, targetElements, activePreview?.elementsTruncated)]));
  // Replies still hidden after any fetched earlier pages.
  const earlierCount = (c: DesignComment) => earlierThreads?.get(c.id)?.replyOffset ?? c.replyOffset ?? earlierReplies(c);
  const earlierCursor = (c: DesignComment) => (earlierThreads?.get(c.id) ?? c).nextBeforeReply;
  const pinAt = (c: DesignComment) =>
    showPins && size ? pinPoint(anchors.get(c.id)?.bbox ?? c.bbox, size, drawnWidth, PIN_TARGET / 2 / pinchZoom, c) : null;
  const pinOrder = groupPins(pinnedComments(thread), pinAt, selected, PIN_TARGET, pinchZoom);
  const pickedGroup = pinOrder.find(group => group.comments[0].id === pinPicker && group.comments.length > 1);
  const closePinPicker = () => setPinPicker(null);

  /** Selects a comment from the list and brings its pin into view: the preview scrolls to it, then the page. */
  const select = (comment: DesignComment) => {
    const next = comment.id === selected && !selection?.replying ? null : comment.id;
    setSelection(next ? { id: next } : null);
    const group = next ? pinOrder.find(group => group.comments.some(c => c.id === next)) : undefined;
    const at = group?.at;
    if (!at) return;
    const inner = pinScrollOffset(at, pinchZoom, { width: shownWidth, height: viewportHeight }, { width: drawnWidth, height: drawnHeight });
    if (!PINCH_ZOOM) {
      previewScroll.current?.scrollTo({ y: inner.y, animated: !reduceMotion });
      horizontalPreviewScroll.current?.scrollTo({ x: inner.x, animated: !reduceMotion });
    } else if (pinchZoom > 1) previewScroll.current?.scrollTo({ ...inner, animated: !reduceMotion });
    const pinOnPage = previewTop.current + at.y * pinchZoom - inner.y;
    pageScroll.current?.scrollTo({ y: Math.max(0, Math.round(pinOnPage - windowHeight / 2)), animated: !reduceMotion });
  };

  /** A tapped pin selects its comment and scrolls the page to its row. */
  const selectFromPin = (comment: DesignComment) => {
    haptic('selection');
    setSelection({ id: comment.id });
    const row = rowRefs.current.get(comment.id);
    if (!row || !listRef.current) return;
    row.measureLayout(listRef.current, (_x, y) => {
      pageScroll.current?.scrollTo({ y: Math.max(0, Math.round(listTop.current + y - (hasGlass ? headerHeight : 0) - geometry.sectionGap)), animated: !reduceMotion });
    });
  };

  const openReply = (comment: DesignComment) => {
    if (comment.id === selected && selection?.replying) replyInput.current?.focus();
    else setSelection({ id: comment.id, replying: true });
  };

  const toggleResolved = (hide: boolean) => {
    haptic('selection');
    setResolvedHidden(key, hide);
    setHideResolved(hide);
    if (hide && selected && allThread.some(c => c.id === selected && c.status === 'resolved')) setSelection(null);
  };

  /** Reloads the listing's first page, dropping later pages and fetched earlier replies so nothing shows a stale copy. */
  const reloadComments = async () => {
    setExtraPages(undefined);
    setEarlierPages(undefined);
    setRefreshed(undefined);
    setMoreError('');
    await comments.reload();
  };
  /**
   * Rebuilds as many comments as were loaded, using the refreshed ordering and revision for every continuation.
   * Verify the written thread at the refreshed revision if resolving moved it beyond that prefix; it never sets the cursor.
   * A refresh that fails falls back to the plain reload.
   */
  const refreshAfterWrite = async (written: DesignComment) => {
    const load = commentLoad.current;
    // The window stands on the first page in view: useLoad's, or the one a previous write's refresh fetched.
    const standsOn = commentSnapshot;
    if (!comments.value || !standsOn) return reloadComments();
    try {
      const rebuilt = await rebuildCommentWindow(loadedComments.length, options => listComments(device, t, name, options));
      const page = await verifiedCommentWindow(rebuilt, written.id, revision => listReplies(device, t, name, written.id, undefined, revision));
      if (load !== commentLoad.current) return;
      setRefreshed({ under: comments.value, page });
      setExtraPages(undefined);
      setEarlierPages(previous => previous?.snapshot !== standsOn ? previous
        : { snapshot: page, threads: threadsAfterWrite(previous.threads, written, standsOn, page) });
    } catch {
      await reloadComments();
    }
  };
  const showPageError = async (e: unknown) => {
    const message = e instanceof Error ? e.message : String(e);
    if (message === COMMENTS_CHANGED_DURING_DOWNLOAD) await reloadComments();
    setMoreError(message);
  };
  const pagingPaused = comments.loading || comments.error !== undefined || refreshing;
  /** Fetches the page after `moreAfter` and appends it; hosts that don't page comments never show the button. */
  const loadMore = async () => {
    if (moreAfter == null || !commentSnapshot || busy || pagingPaused) return;
    const load = commentLoad.current;
    setBusy('more');
    setMoreError('');
    try {
      const page = await listComments(device, t, name, { afterIndex: moreAfter, expectedCommentsModified: commentsModified });
      if (load === commentLoad.current) setExtraPages({
        snapshot: commentSnapshot,
        page: { ...page, comments: mergeCommentPages([extraPage?.comments ?? [], page.comments]) },
      });
    } catch (e) {
      if (load === commentLoad.current) await showPageError(e);
    } finally {
      setBusy(null);
    }
  };
  /** Fetches and prepends the previous slice of this thread. */
  const loadEarlierReplies = async (comment: DesignComment) => {
    const beforeReply = earlierCursor(comment);
    if (beforeReply == null || !commentSnapshot || busy || pagingPaused) return;
    const load = commentLoad.current;
    setBusy(`replies:${comment.id}`);
    setMoreError('');
    try {
      const page = await listReplies(device, t, name, comment.id, beforeReply, commentsModified);
      if (page && load === commentLoad.current) {
        const previous = earlierThreads?.get(comment.id);
        const replies = [...(page.replies ?? []), ...(previous?.replies ?? [])];
        setEarlierPages({ snapshot: commentSnapshot, threads: new Map(earlierThreads).set(comment.id, { ...page, replies }) });
      }
    } catch (e) {
      if (load === commentLoad.current) await showPageError(e);
    } finally {
      setBusy(null);
    }
  };
  const refresh = async () => {
    if (refreshing) return;
    setRefreshing(true);
    setStatusError('');
    const [previewOk] = await Promise.all([preview.reload(), reloadComments()]);
    if (previewOk) setError('');
    setRefreshing(false);
  };
  const tap = (shown: Point) => {
    if (!pinPreview || !size || !canPin || saving) return;
    haptic('light');
    setSelection(null);
    setError('');
    setDraft({
      at: tapToArtboard(shown, size, drawnWidth),
      expected: {
        checkoutId: pinPreview.checkoutId,
        modified: pinPreview.modified,
        renderRevision: pinPreview.renderRevision,
      },
    });
  };
  const openElementPicker = () => {
    if (canPin && !saving) {
      setElementQuery('');
      setElementLimit(ELEMENT_PIN_PAGE_SIZE);
      setElementPicker(keyAndView);
    }
  };
  const chooseElement = (chosen: ReturnType<typeof elementPinTargets>[number]) => {
    if (!pinPreview || !canPin || saving) return;
    haptic('light');
    closeElementPicker();
    setSelection(null);
    setError('');
    setDraft({
      at: chosen.at,
      target: chosen.element,
      expected: {
        checkoutId: pinPreview.checkoutId,
        modified: pinPreview.modified,
        renderRevision: pinPreview.renderRevision,
      },
    });
  };
  // The board's centre in shown points, through the same tap path, so the same composer opens.
  const pinAtCenter = () => tap({ x: drawnWidth / 2, y: drawnHeight / 2 });
  const onPinAction = (e: AccessibilityActionEvent) => {
    if (e.nativeEvent.actionName === 'activate' || e.nativeEvent.actionName === PICK_ELEMENT_ACTION) openElementPicker();
    else if (e.nativeEvent.actionName === PIN_CENTER_ACTION) pinAtCenter();
  };
  const cancel = () => {
    if (saving) return;
    const discard = () => {
      setDraft(null);
      setText('');
      setError('');
    };
    if (!text.trim()) return discard();
    Alert.alert(DISCARD_TITLE, 'Your comment isn’t posted.', [
      { text: 'Keep Editing', style: 'cancel' },
      { text: 'Discard', style: 'destructive', onPress: discard },
    ]);
  };
  const submit = async () => {
    const body = text.trim();
    if (!draft || staleAnchor || !canPin || !body || busy || commentLimit(body).over) return;
    setBusy('new');
    setError('');
    try {
      await addComment(device, t, name, draft.at.x, draft.at.y, body, draft.expected);
      haptic('success');
      release();
      setDraft(null);
      setText('');
      await reloadComments();
    } catch (e) {
      haptic('error');
      if (isPinRevisionConflict(e)) {
        setDraft({ ...draft, staleAnchor: true, rejectedPreview: activePreview });
      }
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };
  const editReply = (id: string, value: string) => {
    setReplyDrafts(drafts => updateReplyDraft(drafts, id, { text: value }));
  };
  /** Cancel closes the reply box: at once when it's empty, else after the same discard question as the composer. */
  const cancelReply = (comment: DesignComment) => {
    if (busy === `reply:${comment.id}`) return;
    const close = () => setSelection(current => current?.id === comment.id ? { id: comment.id } : current);
    if (replyCancelAction(replyDrafts.get(comment.id)) === 'close') return close();
    Alert.alert(DISCARD_TITLE, REPLY_DISCARD_MESSAGE, [
      { text: 'Keep Editing', style: 'cancel' },
      { text: 'Discard', style: 'destructive', onPress: () => { setReplyDrafts(drafts => updateReplyDraft(drafts, comment.id)); close(); } },
    ]);
  };
  const sendReply = async (comment: DesignComment) => {
    if (!canSendReply || !checkout || replyRevisionMissing) return;
    // The box counts the cleaned text, so the send path validates exactly what replyToComment sends.
    const raw = replyDrafts.get(comment.id)?.text ?? '';
    const { body, limit } = replyLimit(raw);
    if (!body) return;
    if (limit.over) {
      haptic('error');
      setReplyDrafts(drafts => updateReplyDraft(drafts, comment.id, { text: raw, error: limit.hint ?? 'That reply is over the byte limit.' }));
      return;
    }
    setBusy(`reply:${comment.id}`);
    setReplyDrafts(drafts => updateReplyDraft(drafts, comment.id, { text: body }));
    try {
      const written = await replyToComment(device, t, comment.id, body, checkout, commentsModified);
      haptic('success');
      setReplyDrafts(drafts => updateReplyDraft(drafts, comment.id));
      await refreshAfterWrite(written);
    } catch (e) {
      haptic('error');
      if (isOutdatedError(e)) setReplyOutdated(true);
      else setReplyDrafts(drafts => updateReplyDraft(drafts, comment.id, {
        text: body, error: e instanceof Error ? e.message : String(e),
      }));
    } finally {
      setBusy(null);
    }
  };
  const toggle = async (comment: DesignComment) => {
    if (busy || !canToggle || !checkout) return;
    setBusy(comment.id);
    try {
      const written = await setCommentStatus(device, t, comment.id, comment.status === 'open' ? 'resolved' : 'open', checkout, commentsModified);
      haptic('success');
      await refreshAfterWrite(written);
    } catch (e) {
      haptic('error');
      setStatusError((e as Error).message);
    } finally {
      setBusy(null);
    }
  };

  const header = <><Stack.Screen options={{ ...PUSHED_HEADER, title: artboardTitle(name) }} /><HeaderActions /></>;
  const page = (children: React.ReactNode) => (
    <PushedScroll scroll={scroll} scrollRef={pageScroll} refreshControl={<RefreshControl refreshing={refreshing} onRefresh={refresh} />}>{header}{children}</PushedScroll>
  );
  if (!supported) return page(<EmptyState icon={DESIGN_ICON} title={outdated(computer)} style={hub.empty} />);

  // At a theme or width override pins neither show nor place: show one combined notice and a one-tap way back.
  const overrideNotice = pinOverrideNotice({ ownTheme, ownWidth, widthPinHint, themePinHint });
  const resetBoardView = (reset: PinOverrideReset) => {
    haptic('selection');
    if (reset === 'theme' || reset === 'both') setThemeChoice('board');
    if (reset === 'width' || reset === 'both') setWidthChoice('board');
  };
  const previewContent = activePreview && (
    <View>
      {/* Pins are the preview's siblings, so VoiceOver reaches each one. */}
      <Pressable disabled={!canPin || saving} onPress={e => tap({ x: e.nativeEvent.locationX, y: e.nativeEvent.locationY })} accessibilityRole="image"
        accessibilityLabel={`Preview of ${artboardTitle(name)}`} accessibilityHint={canPin && !saving ? 'Tap a spot to comment on it, or activate to choose an element' : undefined}
        accessibilityActions={canPin && !saving ? PIN_ACTIONS : undefined} onAccessibilityAction={onPinAction} onAccessibilityTap={openElementPicker}>
        <Image source={{ uri: activePreview.uri }} style={{ width: drawnWidth, height: drawnHeight }} contentFit="contain"
          onLoad={e => {
            setPixels({ uri: activePreview.uri, width: e.source.width, height: e.source.height });
            rememberAspect(aspectScope, aspectBoard, e.source.height / e.source.width);
          }} />
      </Pressable>
      {pinOrder.map(group => {
        const c = group.comments[0];
        const grouped = group.comments.length > 1;
        const unverified = group.comments.some(member => anchors.get(member.id)?.unverified === true);
        const stale = unverified || group.comments.some(member => anchors.get(member.id)?.moved === true);
        return <Pin key={c.id} at={group.at} zoom={pinchZoom} number={grouped ? group.comments.length : c.number} selected={group.selected} stale={stale} unverified={unverified}
          label={pinGroupLabel(group.comments)} grouped={grouped}
          onPress={() => grouped ? setPinPicker(c.id) : selectFromPin(c)} kind={group.kind} />;
      })}
      {draftPin && <Pin at={draftPin} zoom={pinchZoom} number="+" kind="draft" selected />}
    </View>
  );
  const previewCard = activePreview ? (
    <Card onLayout={e => { previewTop.current = e.nativeEvent.layout.y; }}>
      <InnerCard style={styles.previewCard} onLayout={e => setMeasured(Math.round(e.nativeEvent.layout.width))}>
        {PINCH_ZOOM ? (
          <ScrollView ref={previewScroll} scrollEventThrottle={16} onScroll={trackPinch} onScrollEndDrag={trackPinch}
            maximumZoomScale={MAX_ZOOM} minimumZoomScale={1} pinchGestureEnabled bouncesZoom centerContent
            showsHorizontalScrollIndicator={false} showsVerticalScrollIndicator={false} style={{ height: viewportHeight }}>
            {previewContent}
          </ScrollView>
        ) : (
          <ScrollView ref={previewScroll} nestedScrollEnabled scrollEnabled={drawnHeight > viewportHeight} style={{ height: viewportHeight }}>
            <ScrollView ref={horizontalPreviewScroll} horizontal scrollEnabled={drawnWidth > shownWidth} style={{ height: drawnHeight }}>
              {previewContent}
            </ScrollView>
          </ScrollView>
        )}
      </InnerCard>
      {!PINCH_ZOOM && (
        <View style={styles.zoomBar}>
          <Button label={`Zoom ${stepZoom}×`} size="small" variant="raised" accessibilityLabel={`Zoom ${stepZoom}×`}
            accessibilityHint={`Changes the zoom to ${nextZoom(stepZoom)}×`} onPress={() => { haptic('selection'); setStepZoom(nextZoom); }} />
        </View>
      )}
      {overrideNotice && (overrideNotice.action ? (
        <View style={styles.widthHint}>
          <Text style={[type.footnote, styles.widthHintText, { color: colors.muted }]}>{overrideNotice.text}</Text>
          <Button label={overrideNotice.action.label} size="small" variant="raised" disabled={preview.loading}
            accessibilityHint={overrideNotice.action.hint} onPress={() => resetBoardView(overrideNotice.action!.reset)} />
        </View>
      ) : (
        <Text style={[type.footnote, styles.previewHint, { color: colors.muted }]}>{overrideNotice.text}</Text>
      ))}
    </Card>
  ) : preview.error ? (
    <Banner visible tone="info" title="No preview" body={preview.error} action={{ label: 'Retry', onPress: () => void preview.reload() }} />
  ) : boardError ? (
    <Banner visible tone="warning" title="Artboard unreadable" body={boardError} />
  ) : <Loading rows={5} />;

  // Theme and width presets: shown busy and disabled while a render loads, so a burst of taps never queues renders on the
  // computer, and hidden under "Artboard unreadable", where there is nothing to re-render. Each is captioned, since both
  // start with a "Board" option.
  const unreadable = !activePreview && !preview.error && !!boardError;
  const switching = preview.loading;
  const viewSwitch = (caption: string, control: React.ReactNode) => (
    <View style={[styles.switch, switching && styles.busySwitch]} pointerEvents={switching ? 'none' : 'auto'}
      accessibilityState={{ busy: switching, disabled: switching }}>
      <Text style={[type.caption, styles.switchCaption, { color: colors.muted }]}>{caption}</Text>
      {control}
    </View>
  );
  const viewControls = unreadable ? null : (
    <Card style={styles.controls}>
      {viewSwitch('Theme', <Segmented options={THEME_OPTIONS} value={themeChoice} accessibilityLabel="Preview theme"
        disabled={switching} busy={switching} onChange={v => { if (!preview.loading) setThemeChoice(v); }} />)}
      {viewSwitch('Width', <Segmented options={WIDTH_OPTIONS} value={widthChoice} accessibilityLabel="Preview width"
        disabled={switching} busy={switching} onChange={v => { if (!preview.loading) setWidthChoice(v); }} />)}
    </Card>
  );

  const limit = commentLimit(text);
  // The pin's spot by name: the element under it when the host sent a hit map, else the page area. Exact coordinates stay in the hint.
  const draftLabel = draft?.target ? `Comment on ${friendlyTarget(draft.target.tag, draft.target.label)}` : draft ? draftTarget(draft.at, size ? { width: size.width / size.scale, height: size.height / size.scale } : { width: 0, height: 0 }, activePreview?.elements) : '';
  const composer = draft && (
    <CardTitled title={staleAnchor ? 'Artboard updated' : 'New comment'}>
      {!staleAnchor && <Text accessibilityHint={`Pinned at ${draftWhere(draft.at)}`} style={[type.caption, styles.hint, { color: colors.muted }]}>{draftLabel}</Text>}
      {refreshError !== undefined ? (
        <Text style={[type.footnote, styles.hint, { color: colors.muted }]}>Retry the refresh before posting your comment.</Text>
      ) : staleAnchor && canPin ? <Text style={[type.footnote, styles.hint, { color: colors.muted }]}>Tap the preview to place your pin again.</Text> : null}
      <TextInput value={text} onChangeText={setText} autoFocus multiline maxLength={MAX_COMMENT} placeholder="What should change here?"
        placeholderTextColor={colors.faint} accessibilityLabel="Comment" editable={!saving}
        style={[type.body, styles.input, { color: colors.text, backgroundColor: colors.cardInner, borderColor: colors.borderInner }]} />
      {limit.hint && <Text accessibilityLiveRegion="polite" style={[type.footnote, styles.hint, { color: limit.over ? colors.danger : colors.muted }]}>{limit.hint}</Text>}
      <View style={styles.actions}>
        <Button label="Cancel" variant="plain" disabled={saving} onPress={cancel} />
        <Button label={saving ? 'Saving…' : 'Comment'} variant="primary" loading={saving} disabled={staleAnchor || !canPin || !text.trim() || limit.over || !!busy} onPress={() => void submit()} />
      </View>
    </CardTitled>
  );

  const commentsWarning = commentsCorrupt ? '' : commentSnapshot?.warning?.trim() ?? '';
  const resolvedToggle = resolvedCount > 0 && (
    <Row title="Hide resolved" subtitle={`${resolvedCount} resolved`}
      trailing={<Toggle value={hideResolved} onValueChange={toggleResolved} accessibilityLabel="Hide resolved comments" />} />
  );
  const list = comments.value ? (
    thread.length ? (
      <View ref={listRef} collapsable={false} onLayout={e => { listTop.current = e.nativeEvent.layout.y; }}>
        <CardTitled title="Comments">
          {resolvedToggle}
          {thread.map(c => (
            <View key={c.id}>
              <View collapsable={false} ref={row => { if (row) rowRefs.current.set(c.id, row); else rowRefs.current.delete(c.id); }}>
                <CommentRow comment={c} subtitle={commentSubtitle(c, commentTarget(c, targetElements, anchors.get(c.id)), showPins && !pinAt(c), anchors.get(c.id)?.moved === true, anchors.get(c.id)?.unverified === true)} selected={c.id === selected}
                  pinned={c.status === 'open' && !!pinAt(c)} onPress={() => select(c)}
                  onReply={replyShown === 'open' ? () => openReply(c) : undefined}
                  status={canResolve ? { loading: busy === c.id, disabled: !canToggle || !!busy, onPress: () => void toggle(c) } : undefined} />
              </View>
              {c.note ? <Message author={c.noteTrusted === true ? 'Agent note' : c.noteTrusted === false ? 'From file' : 'Note · unverified'} text={c.note} /> : null}
              {earlierCount(c) > 0 && (
                <View style={styles.earlier}>
                  <Text style={[type.footnote, styles.earlierText, { color: colors.muted }]}>
                    {`${earlierCount(c)} earlier ${earlierCount(c) === 1 ? 'reply' : 'replies'} not shown`}
                  </Text>
                  {earlierCursor(c) != null && <Button label="Load earlier replies" size="small" variant="plain" loading={busy === `replies:${c.id}`}
                    disabled={pagingPaused || (!!busy && busy !== `replies:${c.id}`)}
                    accessibilityLabel={`Load earlier replies to comment ${c.number}`} onPress={() => void loadEarlierReplies(c)} />}
                </View>
              )}
              {earlierThreads?.get(c.id)?.replies?.map(reply => <Message key={reply.id} author={replyAuthor(reply, c)} at={reply.createdAt} text={reply.text} />)}
              {c.replies?.map(reply => <Message key={reply.id} author={replyAuthor(reply, c)} at={reply.createdAt} text={reply.text} />)}
              {/* The reply box follows the conversation it answers, as on desktop. */}
              {c.id === selected && selection?.replying && replyShown === 'open' && (
                <>
                  <ReplyBox inputRef={replyInput} number={c.number} value={replyDrafts.get(c.id)?.text ?? ''} onChange={value => editReply(c.id, value)}
                    onSend={() => void sendReply(c)} onCancel={() => cancelReply(c)} pending={busy === `reply:${c.id}`} disabled={!canSendReply || replyRevisionMissing}
                    error={replyDrafts.get(c.id)?.error ?? ''} />
                  {currentComments && replyRevisionMissing && (
                    <Text style={[type.footnote, styles.replyHint, { color: colors.muted }]}>Pull to refresh comments before replying.</Text>
                  )}
                </>
              )}
              {c.id === selected && replyShown === 'update' && <Text style={[type.footnote, styles.replyHint, { color: colors.muted }]}>{REPLY_UPDATE_HINT}</Text>}
            </View>
          ))}
        </CardTitled>
      </View>
    ) : resolvedToggle ? (
      <CardTitled title="Comments">{resolvedToggle}</CardTitled>
    ) : !commentsCorrupt && !commentsTruncated && <Text style={[type.footnote, styles.hint, { color: colors.muted }]}>{canPin ? 'No comments yet. Tap the preview to add one.' : 'No comments yet.'}</Text>
  ) : comments.error ? (
    <Banner visible tone="danger" title="Couldn’t load the comments" body={comments.error}
      action={{ label: 'Retry', onPress: () => void reloadComments(), loading: comments.loading }} />
  ) : comments.loading ? (
    <View style={styles.loadingComments} accessible accessibilityLabel="Loading comments">
      <ActivityIndicator size="small" color={colors.muted} />
      <Text style={[type.footnote, { color: colors.muted }]}>Loading comments…</Text>
    </View>
  ) : null;

  return page(
    <>
      <Banner visible={checkoutMismatch} tone="warning" title="Checkout mismatch"
        body="The preview and comments came from different checkouts. Refresh both to use pins and update comments."
        action={{ label: 'Refresh', onPress: () => void refresh(), loading: checking || refreshing }} />
      <Banner visible={showRefreshError} tone="warning" title="Couldn’t refresh the artboard"
        body={`The preview or comments may be out of date. ${refreshError ?? ''}`}
        action={{ label: 'Retry', onPress: () => void refresh(), loading: checking }} />
      {previewCard}
      {viewControls}
      <Banner visible={commentsCorrupt} tone="warning" title="Comments file damaged"
        body="comments.json is damaged. Open Design Studio on desktop and choose Reset comments before adding or updating comments. Resetting keeps a comments.json.corrupt backup and clears saved comments." />
      {(updateForPin || updateForStatus) && <Text style={[type.footnote, styles.hint, { color: colors.muted }]}>
        Update PandaCode on desktop to {updateForPin && updateForStatus ? 'add, resolve, or reopen' : updateForStatus ? 'resolve or reopen' : 'add'} comments from mobile.
      </Text>}
      {composer}
      <Banner visible={!!error} tone="danger" title="Couldn’t save" body={error}
        action={draft?.rejectedPreview ? { label: 'Refresh preview', onPress: () => void refresh(), loading: checking || refreshing } : undefined} />
      {archived ? (
        <Text style={[type.footnote, styles.hint, { color: colors.muted }]}>Comments are read-only because this task is archived.</Text>
      ) : <AccessNote device={device} methods={['design.comment', 'design.resolve', 'design.reply']} />}
      <Banner visible={!!commentsWarning} tone="warning" title="Comments warning" body={commentsWarning} />
      <Banner visible={commentsTruncated} tone="warning" title="Some comments not shown"
        body="Older comments or replies were left out to fit the response. Open Design Studio on desktop to read all comments, or update PandaCode on desktop to load more here." />
      <Banner visible={!!statusError} tone="danger" title="Couldn’t update the comment" body={statusError}
        action={{ label: 'Refresh', onPress: () => void refresh(), loading: checking }} />
      {list}
      {moreAfter != null && !commentsCorrupt && (
        <Button label="Load more comments" variant="raised" loading={busy === 'more'} disabled={pagingPaused || (!!busy && busy !== 'more')}
          accessibilityHint="Loads more comments from the computer" onPress={() => void loadMore()} />
      )}
      <Banner visible={!!moreError} tone="danger" title="Couldn’t load more" body={moreError} />
      <Modal visible={elementPicker === keyAndView && canPin && !saving} presentationStyle="pageSheet" animationType={reduceMotion ? 'none' : 'slide'} onRequestClose={closeElementPicker}>
        <SafeAreaView style={[styles.pinPicker, { backgroundColor: colors.background }]} accessibilityViewIsModal onAccessibilityEscape={closeElementPicker}>
          <ScrollView contentContainerStyle={styles.pinPickerContent} keyboardShouldPersistTaps="handled">
            <TextInput value={elementQuery} onChangeText={value => { setElementQuery(value); setElementLimit(ELEMENT_PIN_PAGE_SIZE); }}
              accessibilityLabel="Search elements" accessibilityHint="Filters elements by label, tag, or id"
              placeholder="Search by label, tag, or id" placeholderTextColor={colors.faint} autoCapitalize="none" autoCorrect={false}
              style={[styles.searchInput, type.body, { color: colors.text, borderColor: colors.border }]} />
            <Text style={[type.footnote, { color: colors.muted }]}>{elementPage.summary}</Text>
            <CardTitled title="Choose element to comment on">
              {elementTargets.map((chosen, index) => (
                <Row key={index} title={chosen.label} accessibilityLabel={chosen.label}
                  accessibilityHint="Starts a comment at the centre of this element" onPress={() => chooseElement(chosen)} />
              ))}
              {!elementTargets.length && <Text style={[type.body, { color: colors.muted }]}>{elementQuery.trim() ? 'No matching elements. Try another search.' : 'No labelled elements in this preview. You can pin at the centre instead.'}</Text>}
            </CardTitled>
            {elementPage.hasMore && <Button label="Show more" variant="raised"
              accessibilityHint={`Shows up to ${ELEMENT_PIN_PAGE_SIZE} more matching elements`}
              onPress={() => setElementLimit(limit => limit + ELEMENT_PIN_PAGE_SIZE)} />}
            <Button label={PIN_CENTER_LABEL} variant="raised" onPress={() => { closeElementPicker(); pinAtCenter(); }} />
            <Button label="Cancel" variant="raised" onPress={closeElementPicker} />
          </ScrollView>
        </SafeAreaView>
      </Modal>
      <Modal visible={!!pickedGroup} presentationStyle="pageSheet" animationType={reduceMotion ? 'none' : 'slide'} onRequestClose={closePinPicker}>
        <SafeAreaView style={[styles.pinPicker, { backgroundColor: colors.background }]} accessibilityViewIsModal onAccessibilityEscape={closePinPicker}>
          <ScrollView contentContainerStyle={styles.pinPickerContent}>
            <CardTitled title="Comments at this spot">
              {pickedGroup?.comments.map(c => (
                <Row key={c.id} title={`Comment ${c.number}`} subtitle={c.text} accessibilityLabel={commentLabel(c)}
                  onPress={() => { closePinPicker(); selectFromPin(c); }} />
              ))}
            </CardTitled>
            <Button label="Close" variant="raised" onPress={closePinPicker} />
          </ScrollView>
        </SafeAreaView>
      </Modal>
    </>,
  );
}

const styles = StyleSheet.create({
  previewCard: { overflow: 'hidden', padding: 0 },
  pin: { position: 'absolute', width: PIN_SIZE, height: PIN_SIZE, borderRadius: PIN_SIZE / 2, borderWidth: 2, alignItems: 'center', justifyContent: 'center' },
  clusterPin: { borderRadius: geometry.chipRadius },
  pinPicker: { flex: 1 },
  pinPickerContent: { padding: geometry.screenMargin, gap: geometry.sectionGap },
  searchInput: { minHeight: 44, padding: geometry.sectionGap, borderRadius: geometry.innerRadius, borderWidth: geometry.hairline },
  selectedPin: { borderWidth: SELECTED_PIN_BORDER, shadowOpacity: 0.45, shadowRadius: 6, shadowOffset: { width: 0, height: 0 } },
  // A moved or unverified anchor is dashed and dimmed; its accessible hint explains which.
  stalePin: { borderStyle: 'dashed', opacity: 0.75 },
  earlier: { flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: geometry.rowInset * 2, paddingBottom: geometry.sectionGap },
  earlierText: { flexShrink: 1 },
  pinText: { fontWeight: '700' },
  input: { margin: geometry.cardPadding, minHeight: 72, paddingHorizontal: geometry.sectionGap, paddingVertical: geometry.sectionGap, borderRadius: geometry.innerRadius, borderCurve: 'continuous', borderWidth: geometry.hairline, textAlignVertical: 'top' },
  actions: { flexDirection: 'row', justifyContent: 'flex-end', gap: 8, padding: geometry.cardPadding },
  hint: { paddingHorizontal: geometry.rowInset },
  loadingComments: { flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: geometry.rowInset, paddingVertical: 4 },
  message: { paddingHorizontal: geometry.rowInset * 2, paddingBottom: geometry.sectionGap, gap: 2 },
  replyAuthor: { fontWeight: '600' },
  replyHint: { paddingHorizontal: geometry.rowInset * 2, paddingBottom: geometry.sectionGap },
  widthHint: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', justifyContent: 'space-between', gap: 8, paddingTop: geometry.cardPadding },
  widthHintText: { flexShrink: 1 },
  controls: { gap: geometry.sectionGap },
  switch: { gap: 4 },
  busySwitch: { opacity: BUSY_OPACITY },
  switchCaption: { paddingHorizontal: geometry.rowInset },
  previewHint: { paddingTop: geometry.cardPadding },
  zoomBar: { flexDirection: 'row', justifyContent: 'flex-end', paddingTop: geometry.cardPadding },
});

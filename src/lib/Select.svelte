<script lang="ts" generics="T extends string | boolean">
  import { t } from './i18n.svelte';
  import { tick } from 'svelte';
  import { Check, ChevronDown } from '@lucide/svelte';

  type Option = { value: T; label: string; disabled?: boolean };
  let { value = $bindable(), options, label, disabled = false, showLabel = false, onchange }:
    { value: T; options: Option[]; label: string; disabled?: boolean; showLabel?: boolean; onchange?: (value: T) => void } = $props();
  const id = $props.id();
  let root: HTMLDivElement, trigger: HTMLButtonElement;
  let menu = $state<HTMLDivElement>();
  let expanded = $state(false), active = $state(-1);
  let top = $state(0), left = $state(0), width = $state(0), height = $state(280);
  let above = $state(false);
  let search = '', lastTyped = 0;
  let selected = $derived(options.findIndex(option => option.value === value));

  function lastEnabled() {
    for (let index = options.length - 1; index >= 0; index--) if (!options[index].disabled) return index;
    return -1;
  }
  function position() {
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const below = window.innerHeight - rect.bottom - 16;
    const before = rect.top - 16;
    above = below < 180 && before > below;
    height = Math.max(60, Math.min(280, above ? before : below));
    top = above ? rect.top - 8 : rect.bottom + 8;
    width = Math.min(rect.width, window.innerWidth - 32);
    left = Math.max(12, Math.min(rect.left, window.innerWidth - width - 16));
  }
  function reveal() {
    void tick().then(() => menu?.querySelector<HTMLElement>(`[data-index="${active}"]`)?.scrollIntoView({ block: 'nearest' }));
  }
  function open(last = false) {
    if (disabled || !options.some(option => !option.disabled)) return;
    active = selected >= 0 && !options[selected].disabled ? selected : last
      ? lastEnabled() : options.findIndex(option => !option.disabled);
    search = '';
    position(); expanded = true; reveal();
  }
  function choose(index: number) {
    const option = options[index];
    if (disabled || !option || option.disabled) return;
    expanded = false;
    const changed = value !== option.value;
    value = option.value;
    trigger.focus({ preventScroll: true });
    if (changed) onchange?.(value);
  }
  function move(direction: number) {
    let next = active + direction;
    while (next >= 0 && next < options.length) {
      if (!options[next].disabled) { active = next; reveal(); return; }
      next += direction;
    }
  }
  function keydown(event: KeyboardEvent) {
    if (disabled || event.isComposing) return;
    const key = event.key;
    if (key === 'Tab') { expanded = false; return; }
    if (key === 'Escape') {
      if (expanded) { event.preventDefault(); event.stopPropagation(); expanded = false; }
      return;
    }
    if (['ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter', ' '].includes(key)) {
      event.preventDefault();
      if (!expanded) {
        open(key === 'ArrowUp');
        if (key === 'Home' || key === 'End') {
          active = key === 'Home' ? options.findIndex(option => !option.disabled) : lastEnabled();
          reveal();
        }
        return;
      }
      if (key === 'Enter' || key === ' ') choose(active);
      else if (key === 'ArrowDown' || key === 'ArrowUp') move(key === 'ArrowDown' ? 1 : -1);
      else {
        active = key === 'Home' ? options.findIndex(option => !option.disabled) : lastEnabled();
        reveal();
      }
    } else if (key.length === 1 && !event.metaKey && !event.ctrlKey && !event.altKey) {
      event.preventDefault();
      if (!expanded) open();
      const now = Date.now();
      search = now - lastTyped > 700 ? key : search + key;
      lastTyped = now;
      const found = options.findIndex(option => !option.disabled && option.label.toLocaleLowerCase().startsWith(search.toLocaleLowerCase()));
      if (found >= 0) { active = found; reveal(); }
    }
  }
  $effect(() => { if (disabled) expanded = false; });
  $effect(() => {
    if (!expanded) return;
    function outside(event: PointerEvent) { if (!root.contains(event.target as Node)) expanded = false; }
    function scroll(event: Event) { if (!menu?.contains(event.target as Node)) position(); }
    document.addEventListener('pointerdown', outside);
    document.addEventListener('scroll', scroll, true);
    window.addEventListener('resize', position);
    return () => {
      document.removeEventListener('pointerdown', outside);
      document.removeEventListener('scroll', scroll, true);
      window.removeEventListener('resize', position);
    };
  });
</script>

<div class="select-field" class:field={showLabel}>
  {#if showLabel}<label for={`${id}-trigger`}>{label}</label>{/if}
  <div class="select-control" bind:this={root} onfocusout={(event) => { if (!root.contains(event.relatedTarget as Node)) expanded = false; }}>
    <button bind:this={trigger} id={`${id}-trigger`} type="button" class="select-trigger" class:expanded {disabled}
      role="combobox" aria-label={label} aria-haspopup="listbox" aria-expanded={expanded}
      aria-controls={`${id}-list`} aria-activedescendant={expanded && active >= 0 ? `${id}-option-${active}` : undefined}
      onclick={() => { if (expanded) expanded = false; else open(); }} onkeydown={keydown}>
      <span>{options[selected]?.label ?? t("선택하세요")}</span><ChevronDown size={17} aria-hidden="true" />
    </button>
    {#if expanded}
      <div bind:this={menu} id={`${id}-list`} class="select-menu" class:above role="listbox" aria-label={label}
        style:top={`${top}px`} style:left={`${left}px`} style:width={`${width}px`} style:max-height={`${height}px`}>
        {#each options as option, index}
          <button id={`${id}-option-${index}`} type="button" role="option" tabindex="-1" data-index={index}
            class="select-option" class:highlighted={active === index} class:chosen={selected === index}
            aria-selected={selected === index} aria-disabled={option.disabled || undefined}
            onpointerdown={(event) => event.preventDefault()} onpointermove={() => { if (!option.disabled) active = index; }}
            onclick={() => choose(index)}>
            <span>{option.label}</span>{#if selected === index}<Check size={16} strokeWidth={2.5} aria-hidden="true" />{/if}
          </button>
        {/each}
      </div>
    {/if}
  </div>
</div>

@prepend('fixture')pre-{{ $label }};@endprepend
@push('fixture')push-{{ $label }}-{{ $count }};@endpush
@pushOnce('fixture', 'shared')once-push;@endPushOnce
<article><button id="{{ $label }}" wire:click="increment">{{ $count }}</button>@once<strong class="stack-once">once</strong>@endonce</article>

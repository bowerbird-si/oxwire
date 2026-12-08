<section id="eager">
<output id="wire-probe">{{ $attributes->wire('model') }}|{{ $attributes->wire('model')->value() }}|{{ $attributes->wire('model')->name() }}|{{ $attributes->wire('model')->directive() }}|{{ implode(',', $attributes->wire('model')->modifiers()->all()) }}|{{ $attributes->wire('model')->hasModifier('live') ? 'yes' : 'no' }}|{{ $attributes->wire('none') }}|{{ $attributes->wire('none')->value() === false ? 'false' : 'other' }}|{{ $attributes->wire('none')->directive() === false ? 'false' : 'other' }}|{{ (string) $attributes->wire('model') }}</output>
{{ $slot('caption') }}{{ $slot }}
</section>
@script
@if(true)<script>window.markerProbe = 1</script>@endif
@endscript

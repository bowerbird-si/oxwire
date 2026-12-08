<article>@if($slot->has('slot')){{ $slot('slot') }}@endif @if($slot->has('caption')){{ $slot('caption') }}@endif{{ $slot->has('default') ? $slot : '' }}</article>

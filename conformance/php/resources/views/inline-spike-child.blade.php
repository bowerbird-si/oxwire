<article><label>{{ $label }}</label>@once('inline-claim')<b>once</b>
@if($mode === 'capture')@section('child-capture')<em>from child</em>@endsection @endif
@endonce</article>

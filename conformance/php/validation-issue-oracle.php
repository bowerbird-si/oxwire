<?php

// Focused framework cases for allowlists, conditional messages and rule ordering.
use Illuminate\Contracts\Console\Kernel;
use Illuminate\Support\Facades\Validator;

$app = require __DIR__.'/bootstrap/app.php';
$app->make(Kernel::class)->bootstrap();

function errors(array $input, array $rules, array $messages = [], array $attributes = []): array
{
    return Validator::make($input, $rules, $messages, $attributes)->errors()->toArray();
}

$output = [];
foreach ([
    'literal-dot' => [['camelCase.x' => 'x'], 'camelCase.x'],
    'escaped-dot' => [['camelCase.x' => 'x'], 'camelCase\\.x'],
    'literal-star' => [['a*b' => 'x'], 'a*b'],
    'nested-dot' => [['camelCase' => ['x' => 'x']], 'camelCase'],
    'list' => [['first', 'second'], '0,1'],
    'extra-key' => [['plain' => 'x', 'extra' => 'y'], 'plain'],
] as $id => [$group, $keys]) {
    $output[$id] = errors(['group' => $group], ['group' => ["array:$keys"]]);
}

$template = ':attribute / :Attribute / :ATTRIBUTE | :other / :Other / :OTHER | :value / :Value / :VALUE | :values / :Values / :VALUES';
$output['conditional-cases'] = errors(
    ['mode' => 'go', 'name' => '', 'accepted' => '', 'unless' => '', 'with' => '', 'second' => true, 'dotted.mode' => 'Go'],
    [
        'name' => ['required_if:mode,go'],
        'accepted' => ['required_if_accepted:second'],
        'unless' => ['required_unless:mode,stop'],
        'with' => ['required_with:mode,second'],
        'dotted' => ['required_if:dotted\\.mode,Go'],
        'present' => ['present_unless:mode,stop'],
    ],
    array_fill_keys(['required_if', 'required_if_accepted', 'required_unless', 'required_with', 'present_unless'], $template),
    ['name' => 'écran name', 'mode' => 'launch mode', 'second' => 'second flag'],
);

foreach ([
    'native-bail' => ['abc', 'min:5', ['string', 'bail', 'min:6']],
    'tag-bail' => ['abc', 'min:5', ['string', 'min:6']],
    'native-implicit' => ['', 'required_if:mode,go', ['string', 'min:6', 'required_if:mode,go']],
    'tag-implicit' => ['', 'required_if:mode,go', ['string', 'min:6']],
] as $id => [$nested, $first, $second]) {
    $output[$id] = errors(
        ['mode' => 'go', 'a' => ['b' => $nested], 'a.b' => 'abc'],
        ['a.b' => [$first], 'a\\.b' => $second],
    );
}

// The strings supply Laravel's native kinds before validation starts. A
// successful probe just before the last rule records whether it is reached.
foreach ([
    'deferred-native-bail' => ['abc', 'min:5', 'bail'],
    'deferred-tag-bail' => ['abc', 'min:5', 'max:2'],
    'deferred-native-implicit' => ['', 'required', 'required_if:mode,go'],
    'deferred-tag-implicit' => ['', 'required', 'max:2'],
] as $id => [$nested, $first, $last]) {
    $reached = 0;
    $probe = function ($attribute, $value, $fail) use (&$reached) {
        $reached++;
    };
    $errors = errors(
        ['mode' => 'go', 'a' => ['b' => $nested], 'a.b' => 'abc'],
        ['a.b' => [$first], 'a\.b' => ['string', $probe, $last]],
        ['max' => 'Deferred maximum failed.'],
    );
    $output[$id] = ['errors' => $errors, 'reached_last' => $reached];
}

$output['label-case'] = errors(
    ['mode' => 'go', 'locale' => 'es', 'greek' => 'el', 'georgian' => 'ka', 'ligature' => 'fr', 'rows' => [['mode' => 'go']]],
    [
        'single' => ['required_with:mode'],
        'multiple' => ['required_with:mode,locale'],
        'rows.*.name' => ['required_with:rows.*.mode,locale'],
        'unicode' => ['required_with:locale,greek,georgian,ligature'],
        'confirm' => ['required_if:locale,es'],
    ],
    ['required_with' => ':values | :Values | :VALUES', 'required_if' => ':other | :Other | :OTHER'],
    ['mode' => 'shipping / billing', 'rows.*.mode' => 'pickup / dropoff', 'locale' => 'ǆungla', 'greek' => 'ᾀλφα', 'georgian' => 'თბილისი', 'ligature' => 'ﬃeld'],
);

$calls = 0;
$output['explicit-bail'] = [
    'errors' => errors(
        ['name' => 'abc'],
        ['name' => ['min:5', 'bail', function ($attribute, $value, $fail) use (&$calls) {
            $calls++;
            $fail('late rule ran');
        }]],
    ),
    'late_calls' => $calls,
];

foreach (['before-accepted', 'after-accepted', 'before-accepted-with-prior-implicit'] as $id) {
    $calls = 0;
    $probe = function ($attribute, $value, $fail) use (&$calls) {
        $calls++;
    };
    [$input, $rules] = match ($id) {
        'before-accepted' => [['name' => 'abc'], ['name' => ['min:5', $probe, 'accepted']]],
        'after-accepted' => [['name' => 'abc'], ['name' => ['min:5', 'accepted', $probe]]],
        'before-accepted-with-prior-implicit' => [
            ['name' => ['value' => ''], 'name.value' => 'abc'],
            ['name.value' => ['required'], 'name\\.value' => ['min:5', $probe, 'accepted']],
        ],
    };
    $output[$id] = ['errors' => errors($input, $rules), 'factory_calls' => $calls];
}

echo json_encode($output, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR), "\n";

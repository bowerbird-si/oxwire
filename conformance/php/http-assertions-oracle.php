<?php

// The fixture only needs assertion verdicts. The conformance app intentionally
// does not install PHPUnit. Laravel's TestResponse and all matching run in vendor.
namespace PHPUnit\Framework {
    final class ExpectationFailedException extends \RuntimeException {}

    abstract class Assert {
        public static function assertTrue($actual, $message = ''): void
        {
            if ($actual !== true) throw new ExpectationFailedException($message);
        }

        public static function assertFalse($actual, $message = ''): void
        {
            if ($actual !== false) throw new ExpectationFailedException($message);
        }

        public static function assertSame($expected, $actual): void
        {
            if ($expected !== $actual) throw new ExpectationFailedException();
        }

        public static function assertIsArray($actual): void
        {
            if (! is_array($actual)) throw new ExpectationFailedException();
        }

        public static function assertArrayHasKey($key, $actual): void
        {
            if (! is_array($actual) || ! array_key_exists($key, $actual)) {
                throw new ExpectationFailedException();
            }
        }

        // Used here only to compare sorted lists of array keys.
        public static function assertEquals($expected, $actual): void
        {
            if ($expected != $actual) throw new ExpectationFailedException();
        }
    }
}

namespace {
    use Composer\InstalledVersions;
    use Illuminate\Testing\TestResponse;
    use Symfony\Component\HttpFoundation\Response;

    require __DIR__.'/vendor/autoload.php';

    if (InstalledVersions::getPrettyVersion('laravel/framework') !== 'v13.39.0') {
        throw new RuntimeException('Use the Laravel 13.39.0 conformance installation');
    }

    $split = '{"items":[{"a":1},{"b":2}]}';
    $paths = '{"items":[{"secret":null},{"other":true}]}';
    $cases = [
        ['split_fragment', $split, 'assertJsonFragment', ['a' => 1, 'b' => 2]],
        ['split_missing', $split, 'assertJsonMissing', ['a' => 1, 'b' => 2]],
        ['partial_fragment', '{"a":1}', 'assertJsonFragment', ['a' => 1, 'b' => 2]],
        ['partial_missing', '{"a":1}', 'assertJsonMissing', ['a' => 1, 'b' => 2]],
        ['all_missing', $split, 'assertJsonMissing', ['a' => 2, 'b' => 1]],
        ['empty_fragment', $split, 'assertJsonFragment', []],
        ['empty_missing', $split, 'assertJsonMissing', []],
        ['nested_subset_is_not_a_fragment', '{"a":{"x":1,"y":2}}', 'assertJsonFragment', ['a' => ['x' => 1]]],
        ['nested_order_does_not_matter', '{"items":[10,2,1],"a":{"y":2,"x":1}}', 'assertJsonFragment', ['items' => [1,10,2], 'a' => ['x' => 1,'y' => 2]]],
        ['large_integer_strings_fragment', '{"ids":["9007199254740993","9007199254740992"]}', 'assertJsonFragment', ['ids' => ['9007199254740992', '9007199254740993']]],
        ['large_integer_strings_missing', '{"ids":["9007199254740993","9007199254740992"]}', 'assertJsonMissing', ['ids' => ['9007199254740992', '9007199254740993']]],
        ['signed_integer_strings_at_min', '{"ids":[" -0009223372036854775807 ","-9223372036854775808"]}', 'assertJsonFragment', ['ids' => ['-9223372036854775808', ' -0009223372036854775807 ']]],
        ['integer_strings_straddle_max', '{"ids":["+9223372036854775808","9223372036854775807"]}', 'assertJsonFragment', ['ids' => ['9223372036854775807', '+9223372036854775808']]],
        ['integer_strings_straddle_min', '{"ids":["-9223372036854775808","-9223372036854775809"]}', 'assertJsonFragment', ['ids' => ['-9223372036854775809', '-9223372036854775808']]],
        ['overflow_tie_uses_binary_order', '{"ids":["9223372036854775808","09223372036854775809","-9223372036854775810","-9223372036854775809"]}', 'assertJsonFragment', ['ids' => ['-9223372036854775809', '-9223372036854775810', '09223372036854775809', '9223372036854775808']]],
        ['infinite_numeric_strings_tie_uses_binary_order', '{"ids":["9e999","1e999"]}', 'assertJsonFragment', ['ids' => ['1e999', '9e999']]],
        ['nested_list_is_not_a_prefix', '{"items":[1,2]}', 'assertJsonFragment', ['items' => [1]]],
        ['float_encoding', '{"count":1.0}', 'assertJsonFragment', ['count' => 1]],
        ['escaped_string', '{"name":"é / 🐦"}', 'assertJsonFragment', ['name' => 'é / 🐦']],
        ['string_and_number_are_distinct', '{"count":"1"}', 'assertJsonMissing', ['count' => 1]],
        ['number_prefix_is_not_a_fragment', '{"count":11}', 'assertJsonFragment', ['count' => 1]],
        ['integer_key_zero_searches_an_encoded_list_member', '{"count":111}', 'assertJsonFragment', [11]],
        ['wildcard_present_even_if_null', $paths, 'assertJsonMissingPath', 'items.*.secret'],
        ['wildcard_missing', $paths, 'assertJsonMissingPath', 'items.*.absent'],
        ['wildcard_empty_list', '{"items":[]}', 'assertJsonMissingPath', 'items.*.secret'],
        ['wildcard_empty_object_leaf', '{"items":[{"secret":{}}]}', 'assertJsonMissingPath', 'items.*.secret'],
        ['wildcard_matches_an_object_key', '{"items":{"first":{"secret":{"nested":0}}}}', 'assertJsonMissingPath', 'items.*.secret'],
        ['wildcard_does_not_cross_a_dot', '{"items":{"first":{"nested":{"secret":0}}}}', 'assertJsonMissingPath', 'items.*.secret'],
        ['dotted_literal_key_flattens', '{"items":{"first.secret":true}}', 'assertJsonMissingPath', 'items.*.secret'],
        ['literal_key_at_root', '{"items.0.secret":null}', 'assertJsonMissingPath', 'items.0.secret'],
        ['literal_star_inside_a_segment', '{"items":{"sec*ret":false}}', 'assertJsonMissingPath', 'items.sec*ret'],
        ['overlapping_literal_and_wildcard', '{"items":{"first":{"secret":0}}}', 'assertJsonMissingPath', 'items.*.sec*ret'],
        ['wildcard_requires_nonempty_segment', '{"items":{"":{"secret":true}}}', 'assertJsonMissingPath', 'items.*.secret'],
        ['path_rejects_noncanonical_index', '{"items":[{"id":7}]}', 'assertJsonPath', ['path' => 'items.00.id', 'value' => 7]],
        ['path_accepts_canonical_index', '{"items":[{"id":7}]}', 'assertJsonPath', ['path' => 'items.0.id', 'value' => 7]],
        ['path_accepts_noncanonical_object_key', '{"items":{"00":{"id":7}}}', 'assertJsonPath', ['path' => 'items.00.id', 'value' => 7]],
        ['path_projects_wildcard', '{"items":[{"id":7}]}', 'assertJsonPath', ['path' => 'items.*.id', 'value' => [7]]],
        ['path_projects_object_in_order', '{"items":{"z":{"id":7},"a":{}}}', 'assertJsonPath', ['path' => 'items.*.id', 'value' => [7, null]]],
        ['path_collapses_multiple_wildcards', '{"groups":[{"items":[{"id":7},{"id":8}]},{},{"items":[{"id":9}]}]}', 'assertJsonPath', ['path' => 'groups.*.items.*.id', 'value' => [7, 8, 9]]],
        ['path_projects_empty_list', '{"items":[]}', 'assertJsonPath', ['path' => 'items.*.id', 'value' => []]],
        ['path_missing_defaults_to_null', '{"items":[{"id":7}]}', 'assertJsonPath', ['path' => 'items.00.id', 'value' => null]],
        ['path_first_rejects_scalar', '{"key":42}', 'assertJsonPath', ['path' => 'key.{first}', 'value' => null]],
        ['path_last_rejects_scalar', '{"key":42}', 'assertJsonPath', ['path' => 'key.{last}', 'value' => null]],
        ['path_projection_propagates_invalid_selector', '{"items":[42]}', 'assertJsonPath', ['path' => 'items.*.{first}.*', 'value' => []]],
        ['path_first_on_empty_list_defaults_to_null', '{"items":[]}', 'assertJsonPath', ['path' => 'items.{first}', 'value' => null]],
        ['exact_empty_structure_accepts_empty_list', '[]', 'assertExactJsonStructure', []],
        ['exact_empty_structure_accepts_empty_object', '{}', 'assertExactJsonStructure', []],
        ['exact_empty_structure_rejects_list_with_entry', '[42]', 'assertExactJsonStructure', []],
        ['exact_empty_structure_rejects_scalar', '42', 'assertExactJsonStructure', []],
        ['exact_structure_accepts_list_with_expected_index', '[42]', 'assertExactJsonStructure', [0]],
        ['exact_structure_rejects_additional_index', '[42,43]', 'assertExactJsonStructure', [0]],
        ['exact_structure_checks_wildcard_children', '{"items":[{"id":7,"extra":true}]}', 'assertExactJsonStructure', ['items' => ['*' => ['id']]]],
        ['exact_structure_allows_extra_keys_with_sole_literal_star', '{"*":1,"other":2}', 'assertExactJsonStructure', ['*']],
        ['exact_structure_requires_sole_literal_star', '{"other":2}', 'assertExactJsonStructure', ['*']],
    ];

    // Reversing the pair exposes comparisons that tie incorrectly (or fail
    // to tie). Record <=> too so Rust checks the direction, not just equality.
    $numericPairs = [
        'signed_minimum_trailing_space' => ["-9223372036854775808", "-9223372036854775808 "],
        'signed_minimum_leading_space' => ["-9223372036854775808", " \t-9223372036854775808"],
        'signed_minimum_overflow_tie' => ["-9223372036854775808 ", "\t-0009223372036854775808\v\f"],
        'signed_minimum_decimal' => ["-9223372036854775808", "-9223372036854775808.0 "],
        'signed_maximum_outer_space' => ["9223372036854775807", " +9223372036854775807 \r\n"],
        'past_signed_maximum_outer_space' => ["9223372036854775807", " +9223372036854775808\t"],
        'positive_overflow_tie_with_space' => ["+9223372036854775808", "\t9223372036854775808 "],
        'exponent_without_integer_overflow' => ["9223372036854775807", "+9.223372036854775808e+18 "],
        'positive_twenty_digits_before_exponent' => ["+9223372036854775807", "92233720368547758070e-1"],
        'negative_twenty_digits_before_exponent' => ["-9223372036854775808", "-92233720368547758080E-1"],
        'signed_exponent_with_trailing_decimal_point' => ["+2.E+1\t", "20"],
        'signed_fraction_with_exponent' => ["-.2e+2", " -20"],
        'invalid_exponent' => ["3e+  ", "10"],
        'nul_is_not_whitespace' => ["-20\0", "-2"],
        'non_ascii_space_is_not_whitespace' => ["2\u{a0}", "10"],
    ];
    $comparisons = [];
    foreach ($numericPairs as $name => [$left, $right]) {
        $body = json_encode(['ids' => [$left, $right]], JSON_THROW_ON_ERROR);
        $expected = ['ids' => [$right, $left]];
        $cases[] = ["{$name}_fragment", $body, 'assertJsonFragment', $expected];
        $comparisons["{$name}_fragment"] = $left <=> $right;
        if ($name === 'signed_minimum_trailing_space') {
            $cases[] = ["{$name}_missing", $body, 'assertJsonMissing', $expected];
        }
    }

    // H > L, but PHP compares E and D equal to both H and L. Sorting
    // these lists depends on the small-array insertion and partition probes.
    $symbols = [
        'H' => '9223372036854775807',
        'L' => '9223372036854775806',
        'E' => '9.223372036854775808e18',
        'D' => '9223372036854775808.0',
    ];
    $expand = fn ($pattern) => array_map(fn ($symbol) => $symbols[$symbol], str_split($pattern));
    foreach ([
        'signed_maximum_seven_element_sort' => ['HLLLEHL', 'LLLLHEH'],
        'signed_maximum_eight_element_sort' => ['ELEHLDHL', 'ELEHLLDH'],
        'signed_maximum_partition_sort' => ['HLEDLEELHDHEDDLDL', 'HEDEELHDLHEDDLLLD'],
    ] as $name => [$actual, $expected]) {
        $body = json_encode(['ids' => $expand($actual)], JSON_THROW_ON_ERROR);
        $expected = ['ids' => $expand($expected)];
        $cases[] = ["{$name}_fragment", $body, 'assertJsonFragment', $expected];
        $cases[] = ["{$name}_missing", $body, 'assertJsonMissing', $expected];
    }

    $observed = [];
    foreach ($cases as [$name, $body, $method, $expected]) {
        $response = TestResponse::fromBaseResponse(new Response($body, 422));
        try {
            $args = $method === 'assertJsonPath' ? [$expected['path'], $expected['value']] : [$expected];
            $response->{$method}(...$args);
            $passed = true;
        } catch (\PHPUnit\Framework\ExpectationFailedException | \InvalidArgumentException) {
            $passed = false;
        }
        $observed[$name] = compact('body', 'method', 'expected', 'passed');
        if (isset($comparisons[$name])) {
            $observed[$name]['comparison'] = $comparisons[$name];
        }
    }

    echo json_encode($observed, JSON_PRETTY_PRINT|JSON_UNESCAPED_SLASHES|JSON_UNESCAPED_UNICODE|JSON_THROW_ON_ERROR), PHP_EOL;
}

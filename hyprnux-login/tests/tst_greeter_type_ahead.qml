import QtQuick
import QtTest
import "../modules/greeter/TypeAhead.js" as TypeAhead

/**
 * modules/greeter/TypeAhead.js: what the login card does with keys typed while a submit waits on greetd. The password
 * field masks them whatever greetd asks next (a visible question included); they answer only a secret next question,
 * and only with an Enter typed in the wait and a field that is not empty; before a visible question they are dropped,
 * Enter or not.
 */
TestCase {
    name: "GreeterTypeAhead"

    function test_the_field_masks_what_was_typed_in_the_wait() {
        verify(TypeAhead.masked(true, false, true), "a visible question never shows what was typed blind");
        verify(TypeAhead.masked(true, true, true));
        verify(TypeAhead.masked(false, false, false), "no question yet: the password");
        verify(TypeAhead.masked(true, true, false), "a secret question");
        verify(!TypeAhead.masked(true, false, false), "a visible question, typed after it was seen: in clear");
    }

    function test_a_secret_question_takes_it_only_with_enter() {
        compare(TypeAhead.next(true, true, true, true), "send");
        compare(TypeAhead.next(true, false, true, true), "keep");
        compare(TypeAhead.next(true, true, true, false), "keep", "an emptied field is never sent");
    }

    function test_a_visible_question_drops_it() {
        compare(TypeAhead.next(true, true, false, true), "drop");
        compare(TypeAhead.next(true, false, false, true), "drop");
    }

    function test_nothing_typed_in_the_wait() {
        compare(TypeAhead.next(false, false, true, false), "none");
        compare(TypeAhead.next(false, true, false, true), "none");
    }
}

;;; The macros every Risp environment has.
;;
;; Only `defmacro' forms belong here: `prelude.rs' reads them and binds them
;; without evaluating anything. While one expands it can call the special forms
;; and the functions `prelude.rs' lists in USED, and no others; what it expands
;; to is evaluated where it was called, and can use everything.
;;
;; A docstring begins with the call, as a primitive's does.

(defmacro push (value place)
  "(push VALUE PLACE): Put VALUE in front of the list the variable PLACE holds, and return the new list.

PLACE is the name of a variable, not quoted; anything else signals wrong-type-argument when the macro is expanded. Lists never change in place: the variable gets a new one, and whoever holds the old one still sees that.

Example:
(setq names '(\"b\" \"c\"))
(push \"a\" names) => (\"a\" \"b\" \"c\")"
  (unless (symbolp place)
    (signal 'wrong-type-argument (list 'symbolp place)))
  `(setq ,place (cons ,value ,place)))

(defmacro pop (place)
  "(pop PLACE): Take the first element off the list the variable PLACE holds, and return it.

PLACE is the name of a variable, not quoted; anything else signals wrong-type-argument when the macro is expanded. An empty list stays empty and gives nil.

Example:
(setq names '(\"a\" \"b\"))
(pop names) => \"a\"
names       => (\"b\")"
  (unless (symbolp place)
    (signal 'wrong-type-argument (list 'symbolp place)))
  `(prog1 (car ,place) (setq ,place (cdr ,place))))

(defmacro incf (place &optional delta)
  "(incf PLACE &optional DELTA): Add DELTA, or 1, to the number the variable PLACE holds, and return the sum.

PLACE is the name of a variable, not quoted; anything else signals wrong-type-argument when the macro is expanded.

Example:
(setq count 1)
(incf count)   => 2
(incf count 5) => 7"
  (unless (symbolp place)
    (signal 'wrong-type-argument (list 'symbolp place)))
  `(setq ,place (+ ,place ,(or delta 1))))

(defmacro decf (place &optional delta)
  "(decf PLACE &optional DELTA): Subtract DELTA, or 1, from the number the variable PLACE holds, and return the difference.

PLACE is the name of a variable, not quoted; anything else signals wrong-type-argument when the macro is expanded.

Example:
(setq count 3)
(decf count) => 2"
  (unless (symbolp place)
    (signal 'wrong-type-argument (list 'symbolp place)))
  `(setq ,place (- ,place ,(or delta 1))))

(defmacro if-let (bindings then &rest else)
  "(if-let BINDINGS THEN &rest ELSE): Bind variables as long as their values are non-nil, and evaluate THEN if they all are, or else the forms of ELSE.

BINDINGS is a list of (SYMBOL VALUE), bound in order as `let*' does. The first nil value stops it: the VALUEs after it are not evaluated, and their variables are nil in ELSE.

Example:
(if-let ((entry (assq 'b '((a . 1) (b . 2))))
         (value (cdr entry)))
    (* value 10)
  0) => 20"
  (let ((steps nil)
        (previous t))
    (dolist (binding bindings)
      (unless (and (consp binding) (= (length binding) 2))
        (error "Not a (SYMBOL VALUE) binding: %s" binding))
      (setq steps (cons (list (car binding)
                              (list 'and previous (car (cdr binding))))
                        steps))
      (setq previous (car binding)))
    `(let* ,(reverse steps)
       (if ,previous ,then ,@else))))

(defmacro when-let (bindings &rest body)
  "(when-let BINDINGS &rest BODY): Bind variables as long as their values are non-nil, and evaluate BODY if they all are. Return the value of its last form, or nil.

BINDINGS is a list of (SYMBOL VALUE), as in `if-let'.

Example:
(when-let ((entry (assq 'b '((a . 1) (b . 2)))))
  (cdr entry)) => 2"
  `(if-let ,bindings (progn ,@body)))

(defmacro ignore-errors (&rest body)
  "(ignore-errors &rest BODY): Evaluate BODY and return the value of its last form, or nil if an error stops it.

Every condition counts as an error, as in a `condition-case' handler for `error'. A `throw' is not one, and goes on to its `catch'.

Example:
(ignore-errors (/ 1 0)) => nil
(ignore-errors (/ 6 2)) => 3"
  `(condition-case nil
       (progn ,@body)
     (error nil)))

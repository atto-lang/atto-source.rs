"""Finite evidence classification model, not producer or runtime qualification."""
from itertools import product

BACKENDS = ('java','llvm','net','rust','wasm','forge','attomq','reference')
COMPILERS = frozenset(BACKENDS[:6])
SUBJECTS = ('compiled_atto_guest','runtime_host','reference_model')
EMISSIONS = ('online_linearization_points','reconstructed_after_quiescence')


def classify(backend, subject, emission, flags, mutation=0):
    # Flags: execution, exact tree, artifact binding, oracle pass, complete, nonempty.
    if backend not in COMPILERS or (subject != SUBJECTS[0] and mutation != 1):
        return 'diagnostic_only'
    if not all(flags) and mutation != 2:
        return 'diagnostic_only'
    if emission != EMISSIONS[0] and mutation != 3:
        return 'diagnostic_only'
    return 'online_guest_candidate'


def run():
    count = 0
    classes = dict.fromkeys(('diagnostic_only','online_guest_candidate'),0)
    mutants = [0,0,0]
    for backend,subject,emission,flags in product(BACKENDS,SUBJECTS,EMISSIONS,product((False,True),repeat=6)):
        expected = 'diagnostic_only'
        if (backend in COMPILERS and subject == 'compiled_atto_guest'
                and emission == 'online_linearization_points' and sum(flags)==6):
            expected = 'online_guest_candidate'
        actual = classify(backend,subject,emission,flags)
        if actual != expected:
            raise RuntimeError('classification mismatch')
        classes[actual]+=1
        count+=1
        for i in range(3):
            if classify(backend,subject,emission,flags,i+1)!=expected:
                mutants[i]+=1
    if count!=3072 or list(classes.values())!=[3066,6] or mutants!=[12,378,6]:
        raise RuntimeError('coverage or negative control failed')
    print(count,classes,mutants)

if __name__=='__main__':
    run()

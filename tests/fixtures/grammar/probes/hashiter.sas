data a; if 0 then set b; declare hash h(dataset:"b", ordered:"a"); declare hiter hi("h"); rc = hi.first(); do while(rc=0); rc=hi.next(); end; run;

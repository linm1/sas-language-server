proc sgplot data=a; scatter x=h y=w / group=sex markerattrs=(symbol=circlefilled size=8); reg x=h y=w; xaxis label="H" values=(0 to 10 by 2); run;
